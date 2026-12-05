//! chiacraft (no-bindless-phones, 12-04): shaders for GPUs without descriptor indexing (Mali-G52,
//! Adreno 610). There the textures live in pages (`pages.rs`): 2D array images, a fixed array of
//! [`pages`] of them in set 0, a texture's handle being `page << LAYER_BITS | layer`. The WGSL
//! stays as it is; each shader's naga IR is rewritten here before SPIR-V is written, every
//! sample, load and query of `textures[i]` reading page `i >> LAYER_BITS`, layer `i & LAYER_MASK`.
//!
//! Without descriptor indexing a descriptor array may only be indexed by a value the same for all
//! the invocations running together. Where naga's uniformity analysis says the index can differ
//! between pixels (a block face's texture, a glyph), the sample runs in a loop that takes one page
//! at a time: the first active invocation's page (`subgroupBroadcastFirst`), sampled by those that
//! want it, which then leave; the rest go round again (the "waterfall" loop). Implicit gradients
//! are taken before the loop, so filtering and anisotropy stay as they were. Stages without
//! subgroup operations (the vertex stage on Mali) index directly.

use naga::{
    ArraySize, BinaryOperator, Block, DerivativeAxis, DerivativeControl, Expression, GatherMode, Handle, ImageClass, ImageDimension,
    ImageQuery, Literal, MathFunction, Module, SampleLevel, Scalar, ScalarKind, ShaderStage, Span, Statement, Type, TypeInner,
    proc::TypeResolution,
    valid::{Capabilities, FunctionInfo, ModuleInfo, ShaderStages, SubgroupOperationSet, ValidationFlags, Validator},
};

/// Layers a page holds at most, and the bits of a handle that pick one.
pub const LAYER_BITS: u32 = 8;
pub const LAYERS: u32 = 1 << LAYER_BITS;
pub const LAYER_MASK: u32 = LAYERS - 1;

/// The block page (`Paged::blocks`): handles from `BLOCK_BASE` up are its layers, read from its
/// own binding (set 0, binding 1), and the shared pages stop below it (`BLOCK_SLOT`). Handles stay
/// in 16 bits (some shaders pack two), so it holds `BLOCK_LAYERS` (0xFFFF stays free).
pub const BLOCK_BASE: u32 = 0xF800;
pub const BLOCK_SLOT: u32 = BLOCK_BASE >> LAYER_BITS;
pub const BLOCK_LAYERS: u32 = 0xFFFF - BLOCK_BASE;
/// The block page's binding in the WGSL's group 0 (1 to 4 are the samplers, a set of their own);
/// the SPIR-V puts it at set 0, binding 1 (`block_binding`).
pub const BLOCK_WGSL_BINDING: u32 = 5;

/// The SPIR-V writer's binding for the block page (`BLOCK_WGSL_BINDING` to set 0, binding 1).
pub fn block_binding(map: &mut naga::back::spv::BindingMap) {
    map.insert(
        naga::ResourceBinding { group: 0, binding: BLOCK_WGSL_BINDING },
        naga::back::spv::BindingInfo { descriptor_set: 0, binding: 1, binding_array_size: None },
    );
}

/// What the device allows: how many pages set 0 holds and in which stages subgroup ballots run.
#[derive(Clone, Copy, Debug)]
pub struct Paged {
    pub pages: u32,
    /// Where no subgroup loop runs: a read whose page varies is a switch over slots
    /// `0..switched`, each case at a constant slot (others read directly). 0: read directly.
    pub switched: u32,
    pub fragment_subgroups: bool,
    pub compute_subgroups: bool,
    /// The block textures in one page of their own, bound directly (set 0, binding 1): a sample
    /// whose handle is one of its layers reads it there, at a constant binding, before any
    /// switch or loop (on the A22 terrain's switch was ~33 ms of a 77 ms frame).
    pub blocks: bool,
}

impl Paged {
    fn subgroups(&self, stage: ShaderStage) -> bool {
        match stage {
            ShaderStage::Fragment => self.fragment_subgroups,
            ShaderStage::Compute => self.compute_subgroups,
            _ => false,
        }
    }
}

/// The module rewritten for `stage`, its new info, and how many reads whose index may vary
/// between invocations its entry points make directly (no subgroups in this stage): samples and
/// loads, size and level queries.
pub fn rewrite(module: &Module, info: &ModuleInfo, stage: ShaderStage, paged: Paged) -> Result<(Module, ModuleInfo, [u32; 2]), String> {
    let mut m = module.clone();
    let Some(textures) = m
        .global_variables
        .iter()
        .find(|(_, g)| {
            g.binding
                .as_ref()
                .is_some_and(|b| b.group == 0 && b.binding == 0)
        })
        .map(|(h, _)| h)
    else {
        return Ok((m, info.clone(), [0; 2]));
    };
    let image = m.types.insert(
        Type {
            name: None,
            inner: TypeInner::Image {
                dim: ImageDimension::D2,
                arrayed: true,
                class: ImageClass::Sampled { kind: ScalarKind::Float, multi: false },
            },
        },
        Span::UNDEFINED,
    );
    let array = m.types.insert(
        Type {
            name: None,
            inner: TypeInner::BindingArray { base: image, size: ArraySize::Constant(std::num::NonZeroU32::new(paged.pages).unwrap()) },
        },
        Span::UNDEFINED,
    );
    m.global_variables[textures].ty = array;
    let u32_ty = m
        .types
        .insert(Type { name: None, inner: TypeInner::Scalar(Scalar::U32) }, Span::UNDEFINED);
    let blocks = paged.blocks.then(|| {
        m.global_variables.append(
            naga::GlobalVariable {
                name: Some("blocks".into()),
                space: naga::AddressSpace::Handle,
                binding: Some(naga::ResourceBinding { group: 0, binding: BLOCK_WGSL_BINDING }),
                ty: image,
                init: None,
                memory_decorations: Default::default(),
            },
            Span::UNDEFINED,
        )
    });

    let waterfall = paged.subgroups(stage);
    let mut direct = [0u32; 2];
    // Functions this stage's entry points call: only their reads are counted.
    let mut reach: std::collections::HashSet<Handle<naga::Function>> = Default::default();
    let mut todo: Vec<&Block> = m
        .entry_points
        .iter()
        .filter(|e| e.stage == stage)
        .map(|e| &e.function.body)
        .collect();
    while let Some(b) = todo.pop() {
        for s in b.iter() {
            match s {
                Statement::Call { function, .. } => {
                    if reach.insert(*function) {
                        todo.push(&m.functions[*function].body);
                    }
                }
                Statement::Block(b) => todo.push(b),
                Statement::If { accept, reject, .. } => {
                    todo.push(accept);
                    todo.push(reject);
                }
                Statement::Switch { cases, .. } => todo.extend(cases.iter().map(|c| &c.body)),
                Statement::Loop { body, continuing, .. } => {
                    todo.push(body);
                    todo.push(continuing);
                }
                _ => {}
            }
        }
    }
    let uniform_args = uniform_args(module, info);
    // `render_target(i)` (common.wgsl): an index the shader marks as a render target's.
    let targets: std::collections::HashSet<Handle<naga::Function>> = module
        .functions
        .iter()
        .filter(|(_, f)| f.name.as_deref() == Some("render_target"))
        .map(|(h, _)| h)
        .collect();
    let handles: Vec<_> = m.functions.iter().map(|(h, _)| h).collect();
    for h in handles {
        let fi = &info[h];
        let args = &uniform_args[&h];
        let mut f = std::mem::take(&mut m.functions[h]);
        let mut none = [0u32; 2];
        let count = if reach.contains(&h) { &mut direct } else { &mut none };
        let r = rewrite_function(&mut f, fi, args, &targets, &mut m, textures, blocks, u32_ty, waterfall, paged.switched, count);
        m.functions[h] = f;
        r.map_err(|e| format!("{}: {e}", module.functions[h].name.as_deref().unwrap_or("?")))?;
    }
    for i in 0..m.entry_points.len() {
        let fi = info.get_entry_point(i);
        let mut f = std::mem::take(&mut m.entry_points[i].function);
        let mut none = [0u32; 2];
        let count = if m.entry_points[i].stage == stage { &mut direct } else { &mut none };
        let r = rewrite_function(&mut f, fi, &[], &targets, &mut m, textures, blocks, u32_ty, waterfall, paged.switched, count);
        m.entry_points[i].function = f;
        r.map_err(|e| format!("{}: {e}", m.entry_points[i].name))?;
    }
    let new_info = Validator::new(ValidationFlags::all(), Capabilities::all())
        .subgroup_stages(ShaderStages::all())
        .subgroup_operations(SubgroupOperationSet::all())
        .validate(&m)
        .map_err(|e| format!("rewritten shader invalid: {e:?}"))?;
    Ok((m, new_info, direct))
}

/// Whether `e` is the same for all invocations: naga's analysis, except that an index made only
/// of function arguments every caller passes uniformly (a helper given `p.scene`) counts as
/// uniform; naga takes every argument as varying.
fn uniform(f: &naga::Function, fi: &FunctionInfo, e: Handle<Expression>, args: &[bool]) -> bool {
    if fi[e].uniformity.non_uniform_result.is_none() {
        return true;
    }
    let u = |e| uniform(f, fi, e, args);
    match f.expressions[e] {
        Expression::FunctionArgument(i) => args.get(i as usize).copied().unwrap_or(false),
        Expression::AccessIndex { base, .. } => u(base),
        Expression::Access { base, index } => u(base) && u(index),
        Expression::Binary { left, right, .. } => u(left) && u(right),
        Expression::Unary { expr, .. } | Expression::As { expr, .. } => u(expr),
        Expression::Splat { value, .. } => u(value),
        Expression::Swizzle { vector, .. } => u(vector),
        Expression::Literal(_) | Expression::Constant(_) | Expression::ZeroValue(_) => true,
        _ => false,
    }
}

/// A function or entry point, its info and the calls it makes (callee, arguments).
type Caller<'a> =
    (Option<Handle<naga::Function>>, &'a naga::Function, &'a FunctionInfo, Vec<(Handle<naga::Function>, Vec<Handle<Expression>>)>);

/// For each function, which of its arguments every call passes uniformly (WGSL has no recursion,
/// so starting from "all uniform" and clearing until nothing changes settles).
fn uniform_args(module: &Module, info: &ModuleInfo) -> std::collections::HashMap<Handle<naga::Function>, Vec<bool>> {
    let mut out: std::collections::HashMap<_, _> = module
        .functions
        .iter()
        .map(|(h, f)| (h, vec![true; f.arguments.len()]))
        .collect();
    fn calls(b: &Block, to: &mut Vec<(Handle<naga::Function>, Vec<Handle<Expression>>)>) {
        for s in b.iter() {
            match s {
                Statement::Call { function, arguments, .. } => to.push((*function, arguments.clone())),
                Statement::Block(b) => calls(b, to),
                Statement::If { accept, reject, .. } => {
                    calls(accept, to);
                    calls(reject, to);
                }
                Statement::Switch { cases, .. } => cases.iter().for_each(|c| calls(&c.body, to)),
                Statement::Loop { body, continuing, .. } => {
                    calls(body, to);
                    calls(continuing, to);
                }
                _ => {}
            }
        }
    }
    let mut callers: Vec<Caller> = Vec::new();
    for (h, f) in module.functions.iter() {
        let mut c = Vec::new();
        calls(&f.body, &mut c);
        callers.push((Some(h), f, &info[h], c));
    }
    for (i, e) in module.entry_points.iter().enumerate() {
        let mut c = Vec::new();
        calls(&e.function.body, &mut c);
        callers.push((None, &e.function, info.get_entry_point(i), c));
    }
    loop {
        let mut changed = false;
        for (h, f, fi, c) in &callers {
            let mine = h.map(|h| out[&h].clone()).unwrap_or_default();
            for (g, args) in c {
                for (i, &a) in args.iter().enumerate() {
                    if out[g][i] && !uniform(f, fi, a, &mine) {
                        out.get_mut(g).unwrap()[i] = false;
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            return out;
        }
    }
}

/// Where a `textures[i]` takes its index: an expression, or a constant (`textures[3]`).
#[derive(Clone, Copy)]
enum Index {
    Expr(Handle<Expression>),
    Const(u32),
}

/// One read of the table to rewrite: its index, whether it can differ between invocations, and
/// whether the shader marks it as a render target's (`render_target(i)`).
struct Site {
    index: Index,
    varies: bool,
    target: bool,
}

/// Rewrites `f`: its expressions rebuilt in a new arena, each read's new expressions put just
/// before it (naga wants every operand before its user), every handle mapped to the new arena.
#[allow(clippy::too_many_arguments)]
fn rewrite_function(
    f: &mut naga::Function,
    fi: &FunctionInfo,
    uniform_args: &[bool],
    targets: &std::collections::HashSet<Handle<naga::Function>>,
    m: &mut Module,
    textures: Handle<naga::GlobalVariable>,
    blocks: Option<Handle<naga::GlobalVariable>>,
    u32_ty: Handle<Type>,
    waterfall: bool,
    switched: u32,
    direct: &mut [u32; 2],
) -> Result<(), String> {
    let is_table = |e: &Expression| matches!(e, Expression::GlobalVariable(g) if *g == textures);
    if !f.expressions.iter().any(|(_, e)| is_table(e)) {
        return Ok(());
    }
    // `textures[i]` expressions and their index.
    let mut access: std::collections::HashMap<Handle<Expression>, Index> = Default::default();
    for (h, e) in f.expressions.iter() {
        match *e {
            Expression::Access { base, index } if is_table(&f.expressions[base]) => {
                access.insert(h, Index::Expr(index));
            }
            Expression::AccessIndex { base, index } if is_table(&f.expressions[base]) => {
                access.insert(h, Index::Const(index));
            }
            Expression::Access { base, .. } | Expression::AccessIndex { base, .. } if access.contains_key(&base) => {
                return Err(format!("texture table entry indexed again ({h:?})"));
            }
            _ => {}
        }
    }
    let mut sites: std::collections::HashMap<Handle<Expression>, Site> = Default::default();
    for (h, e) in f.expressions.iter() {
        let img = match *e {
            Expression::ImageSample { image, .. } | Expression::ImageLoad { image, .. } | Expression::ImageQuery { image, .. } => image,
            _ => continue,
        };
        if let Some(&index) = access.get(&img) {
            let varies = match index {
                Index::Expr(i) => !uniform(f, fi, i, uniform_args),
                Index::Const(_) => false,
            };
            let target = match index {
                Index::Expr(i) => matches!(f.expressions[i], Expression::CallResult(c) if targets.contains(&c)),
                Index::Const(_) => false,
            };
            sites.insert(h, Site { index, varies, target });
        }
    }

    let old = std::mem::take(&mut f.expressions);
    let mut new: naga::Arena<Expression> = naga::Arena::new();
    let mut map: Vec<Handle<Expression>> = Vec::with_capacity(old.len());
    let mut inserts: std::collections::HashMap<Handle<Expression>, Block> = Default::default();
    let lit = |v: u32| Expression::Literal(Literal::U32(v));
    for (h, e) in old.iter() {
        let mut e = e.clone();
        adjust_expression(&mut e, &map);
        if access.contains_key(&h) {
            // Kept for whatever still names it (nothing reads through it now): page 0.
            let base = match e {
                Expression::Access { base, .. } | Expression::AccessIndex { base, .. } => base,
                _ => unreachable!(),
            };
            e = Expression::AccessIndex { base, index: 0 };
        }
        let Some(site) = sites.get(&h) else {
            map.push(new.append(e, Span::UNDEFINED));
            continue;
        };
        let mut user = e;
        let global = match user {
            Expression::ImageSample { image, .. } | Expression::ImageLoad { image, .. } | Expression::ImageQuery { image, .. } => {
                match new[image] {
                    Expression::AccessIndex { base, .. } => base,
                    _ => unreachable!(),
                }
            }
            _ => unreachable!(),
        };
        let mut block = Block::new();
        let mut first = new.len();
        // The switch's slots hold the world's mipmapped pages (`pages::SlotKind`). Any read can
        // reach them: samples through any sampler (the sky's sun and moon through a clamp one),
        // loads and queries too (parallax's `pom_height` loads block textures); read directly
        // with a varying index they took the A22's frames to ~1 s (fe2ab05da, 3916bd1d5). Only a
        // read the shader marks as a render target's (`render_target(i)`) never reaches those
        // pages, so a switch would only reach its default case: those read directly (on the A22
        // post's switches cost 15 s of its first start for nothing).
        let switchable = !site.target;
        let mut add = |e: Expression| new.append(e, Span::UNDEFINED);
        let idx = match site.index {
            Index::Const(c) => add(lit(c)),
            Index::Expr(i) => {
                let mapped = map[i.index()];
                if fi[i].ty.inner_with(&m.types).scalar_kind() == Some(ScalarKind::Uint) {
                    mapped
                } else {
                    add(Expression::As { expr: mapped, kind: ScalarKind::Uint, convert: Some(4) })
                }
            }
        };
        let bits = add(lit(LAYER_BITS));
        let mask = add(lit(LAYER_MASK));
        let page = add(Expression::Binary { op: BinaryOperator::ShiftRight, left: idx, right: bits });
        let layer = add(Expression::Binary { op: BinaryOperator::And, left: idx, right: mask });
        let in_loop = waterfall && site.varies;
        let in_switch = !waterfall && site.varies && switched > 0 && switchable;
        if site.varies && !waterfall && !in_switch {
            direct[usize::from(matches!(user, Expression::ImageQuery { .. }))] += 1;
        }
        // The block page (`Paged::blocks`) holds block textures, which any read but a render
        // target's may reach, as the switch's slots do.
        let blocky = blocks.filter(|_| switchable);
        // Implicit gradients, taken before the loop, switch or block page's branch.
        if (in_loop || in_switch || blocky.is_some())
            && let Expression::ImageSample { coordinate, level, gather: None, .. } = &mut user
        {
            let coordinate = *coordinate;
            let grad = |add: &mut dyn FnMut(Expression) -> Handle<Expression>, axis| {
                add(Expression::Derivative { axis, ctrl: DerivativeControl::None, expr: coordinate })
            };
            match *level {
                SampleLevel::Auto => {
                    let x = grad(&mut add, DerivativeAxis::X);
                    let y = grad(&mut add, DerivativeAxis::Y);
                    *level = SampleLevel::Gradient { x, y };
                }
                SampleLevel::Bias(b) => {
                    let x = grad(&mut add, DerivativeAxis::X);
                    let y = grad(&mut add, DerivativeAxis::Y);
                    let k = add(Expression::Math { fun: MathFunction::Exp2, arg: b, arg1: None, arg2: None, arg3: None });
                    let x = add(Expression::Binary { op: BinaryOperator::Multiply, left: x, right: k });
                    let y = add(Expression::Binary { op: BinaryOperator::Multiply, left: y, right: k });
                    *level = SampleLevel::Gradient { x, y };
                }
                _ => {}
            }
        }
        // A handle from `BLOCK_BASE` up: that layer of the block page, at its own binding; the
        // rest of the read below runs only for other handles.
        let mut outer = Block::new();
        let mut in_blocks = None;
        if let Some(blocks) = blocky {
            emit(&mut outer, &new, first);
            let at = new.len();
            let base = new.append(lit(BLOCK_BASE), Span::UNDEFINED);
            let cond = new.append(Expression::Binary { op: BinaryOperator::GreaterEqual, left: idx, right: base }, Span::UNDEFINED);
            emit(&mut outer, &new, at);
            let ty = match &fi[h].ty {
                TypeResolution::Handle(t) => *t,
                TypeResolution::Value(inner) => m
                    .types
                    .insert(Type { name: None, inner: inner.clone() }, Span::UNDEFINED),
            };
            let local = f
                .local_variables
                .append(naga::LocalVariable { name: None, ty, init: None }, Span::UNDEFINED);
            let pointer = new.append(Expression::LocalVariable(local), Span::UNDEFINED);
            let at = new.len();
            let image = new.append(Expression::GlobalVariable(blocks), Span::UNDEFINED);
            let layer = new.append(Expression::Binary { op: BinaryOperator::Subtract, left: idx, right: base }, Span::UNDEFINED);
            let mut read = user.clone();
            match &mut read {
                Expression::ImageSample { image: i, array_index, .. } | Expression::ImageLoad { image: i, array_index, .. } => {
                    *i = image;
                    *array_index = Some(layer);
                }
                // Every layer of the page has the same size and mip count.
                Expression::ImageQuery { image: i, .. } => *i = image,
                _ => unreachable!(),
            }
            let read = new.append(read, Span::UNDEFINED);
            let mut accept = Block::new();
            emit(&mut accept, &new, at);
            accept.push(Statement::Store { pointer, value: read }, Span::UNDEFINED);
            in_blocks = Some((cond, accept, pointer));
            first = new.len();
        }
        let set_image = |user: &mut Expression, image: Handle<Expression>| match user {
            Expression::ImageSample { image: i, array_index, .. } | Expression::ImageLoad { image: i, array_index, .. } => {
                *i = image;
                *array_index = Some(layer);
            }
            Expression::ImageQuery { image: i, query } => {
                *i = image;
                debug_assert!(!matches!(query, ImageQuery::NumLayers));
            }
            _ => unreachable!(),
        };
        let replaced = if in_switch {
            emit(&mut block, &new, first);
            let ty = match &fi[h].ty {
                TypeResolution::Handle(t) => *t,
                TypeResolution::Value(inner) => m
                    .types
                    .insert(Type { name: None, inner: inner.clone() }, Span::UNDEFINED),
            };
            let local = f
                .local_variables
                .append(naga::LocalVariable { name: None, ty, init: None }, Span::UNDEFINED);
            let pointer = new.append(Expression::LocalVariable(local), Span::UNDEFINED);
            let mut cases = Vec::with_capacity(switched as usize + 1);
            for p in 0..=switched {
                let at = new.len();
                let (image, value) = if p < switched {
                    (new.append(Expression::AccessIndex { base: global, index: p }, Span::UNDEFINED), naga::SwitchValue::U32(p))
                } else {
                    (new.append(Expression::Access { base: global, index: page }, Span::UNDEFINED), naga::SwitchValue::Default)
                };
                let mut read = user.clone();
                set_image(&mut read, image);
                let read = new.append(read, Span::UNDEFINED);
                let mut body = Block::new();
                emit(&mut body, &new, at);
                body.push(Statement::Store { pointer, value: read }, Span::UNDEFINED);
                cases.push(naga::SwitchCase { value, body, fall_through: false });
            }
            block.push(Statement::Switch { selector: page, cases }, Span::UNDEFINED);
            Expression::Load { pointer }
        } else if !in_loop {
            let image = new.append(Expression::Access { base: global, index: page }, Span::UNDEFINED);
            set_image(&mut user, image);
            emit(&mut block, &new, first);
            user
        } else {
            emit(&mut block, &new, first);
            let ty = match &fi[h].ty {
                TypeResolution::Handle(t) => *t,
                TypeResolution::Value(inner) => m
                    .types
                    .insert(Type { name: None, inner: inner.clone() }, Span::UNDEFINED),
            };
            let local = f
                .local_variables
                .append(naga::LocalVariable { name: None, ty, init: None }, Span::UNDEFINED);
            let pointer = new.append(Expression::LocalVariable(local), Span::UNDEFINED);
            let chosen = new.append(Expression::SubgroupOperationResult { ty: u32_ty }, Span::UNDEFINED);
            let mut body = Block::new();
            body.push(Statement::SubgroupGather { mode: GatherMode::BroadcastFirst, argument: page, result: chosen }, Span::UNDEFINED);
            let at = new.len();
            let mine = new.append(Expression::Binary { op: BinaryOperator::Equal, left: chosen, right: page }, Span::UNDEFINED);
            emit(&mut body, &new, at);
            let mut accept = Block::new();
            let at = new.len();
            let image = new.append(Expression::Access { base: global, index: chosen }, Span::UNDEFINED);
            set_image(&mut user, image);
            let value = new.append(user, Span::UNDEFINED);
            emit(&mut accept, &new, at);
            accept.push(Statement::Store { pointer, value }, Span::UNDEFINED);
            accept.push(Statement::Break, Span::UNDEFINED);
            body.push(Statement::If { condition: mine, accept, reject: Block::new() }, Span::UNDEFINED);
            block.push(Statement::Loop { body, continuing: Block::new(), break_if: None }, Span::UNDEFINED);
            Expression::Load { pointer }
        };
        let replaced = match in_blocks {
            Some((condition, accept, pointer)) => {
                let value = new.append(replaced, Span::UNDEFINED);
                emit(&mut block, &new, value.index());
                block.push(Statement::Store { pointer, value }, Span::UNDEFINED);
                outer.push(Statement::If { condition, accept, reject: block }, Span::UNDEFINED);
                block = outer;
                Expression::Load { pointer }
            }
            None => replaced,
        };
        let r = new.append(replaced, Span::UNDEFINED);
        map.push(r);
        inserts.insert(h, block);
    }
    f.expressions = new;
    let named = std::mem::take(&mut f.named_expressions);
    f.named_expressions = named
        .into_iter()
        .map(|(h, n)| (map[h.index()], n))
        .collect();
    for (_, l) in f.local_variables.iter_mut() {
        // The new locals have none; the others' are old handles.
        if let Some(i) = l.init.as_mut() {
            *i = map[i.index()];
        }
    }
    let body = std::mem::take(&mut f.body);
    f.body = place(body, &mut inserts, &map, &f.expressions);
    if !inserts.is_empty() {
        // Every read is emitted somewhere; one not found would read the wrong image.
        return Err(format!("{} texture reads not found in the function's body", inserts.len()));
    }
    Ok(())
}

/// Emits the expressions appended to `exprs` since `first` (those that need it) in `block`.
pub(crate) fn emit(block: &mut Block, exprs: &naga::Arena<Expression>, first: usize) {
    let mut start = None;
    let flush = |block: &mut Block, start: &mut Option<u32>, end: u32| {
        if let Some(s) = start.take() {
            block.push(Statement::Emit(naga::Range::from_index_range(s..end, exprs)), Span::UNDEFINED);
        }
    };
    for h in naga::Range::from_index_range(first as u32..exprs.len() as u32, exprs) {
        let i = h.index() as u32;
        if exprs[h].needs_pre_emit() {
            flush(block, &mut start, i);
        } else if start.is_none() {
            start = Some(i);
        }
    }
    flush(block, &mut start, exprs.len() as u32);
}

/// `block` (old handles) with every handle mapped, each read's statements (new handles) put just
/// before the emit of the read, that emit split there. Inserts are taken as they are placed.
fn place(
    block: Block,
    inserts: &mut std::collections::HashMap<Handle<Expression>, Block>,
    map: &[Handle<Expression>],
    exprs: &naga::Arena<Expression>,
) -> Block {
    let m = |h: Handle<Expression>| map[h.index()];
    let mo = |h: Option<Handle<Expression>>| h.map(m);
    // An old range [s, e) in the new arena: from s's new place to (e - 1)'s.
    let range =
        |s: u32, e: u32| naga::Range::from_index_range(map[s as usize].index() as u32..map[e as usize - 1].index() as u32 + 1, exprs);
    let mut out = Block::new();
    for (s, span) in block.span_into_iter() {
        let st = match s {
            Statement::Emit(handles) => {
                let r = handles.index_range();
                let mut start = r.start;
                for h in handles {
                    let at = h.index() as u32;
                    let Some(mut stmts) = inserts.remove(&h) else { continue };
                    if at > start {
                        out.push(Statement::Emit(range(start, at)), span);
                    }
                    out.append(&mut stmts);
                    start = at;
                }
                if start < r.end {
                    out.push(Statement::Emit(range(start, r.end)), span);
                }
                continue;
            }
            Statement::Block(b) => Statement::Block(place(b, inserts, map, exprs)),
            Statement::If { condition, accept, reject } => Statement::If {
                condition: m(condition),
                accept: place(accept, inserts, map, exprs),
                reject: place(reject, inserts, map, exprs),
            },
            Statement::Switch { selector, cases } => Statement::Switch {
                selector: m(selector),
                cases: cases
                    .into_iter()
                    .map(|mut c| {
                        c.body = place(std::mem::take(&mut c.body), inserts, map, exprs);
                        c
                    })
                    .collect(),
            },
            Statement::Loop { body, continuing, break_if } => Statement::Loop {
                body: place(body, inserts, map, exprs),
                continuing: place(continuing, inserts, map, exprs),
                break_if: mo(break_if),
            },
            Statement::Return { value } => Statement::Return { value: mo(value) },
            Statement::Store { pointer, value } => Statement::Store { pointer: m(pointer), value: m(value) },
            Statement::ImageStore { image, coordinate, array_index, value } => {
                Statement::ImageStore { image: m(image), coordinate: m(coordinate), array_index: mo(array_index), value: m(value) }
            }
            Statement::Atomic { pointer, mut fun, value, result } => {
                if let naga::AtomicFunction::Exchange { compare: Some(c) } = &mut fun {
                    *c = m(*c);
                }
                Statement::Atomic { pointer: m(pointer), fun, value: m(value), result: mo(result) }
            }
            Statement::ImageAtomic { image, coordinate, array_index, fun, value } => {
                Statement::ImageAtomic { image: m(image), coordinate: m(coordinate), array_index: mo(array_index), fun, value: m(value) }
            }
            Statement::WorkGroupUniformLoad { pointer, result } => {
                Statement::WorkGroupUniformLoad { pointer: m(pointer), result: m(result) }
            }
            Statement::Call { function, arguments, result } => {
                Statement::Call { function, arguments: arguments.into_iter().map(m).collect(), result: mo(result) }
            }
            Statement::RayQuery { query, mut fun } => {
                use naga::RayQueryFunction as Q;
                match &mut fun {
                    Q::Initialize { acceleration_structure, descriptor } => {
                        *acceleration_structure = m(*acceleration_structure);
                        *descriptor = m(*descriptor);
                    }
                    Q::Proceed { result } => *result = m(*result),
                    Q::GenerateIntersection { hit_t } => *hit_t = m(*hit_t),
                    Q::ConfirmIntersection | Q::Terminate => {}
                }
                Statement::RayQuery { query: m(query), fun }
            }
            Statement::SubgroupBallot { result, predicate } => Statement::SubgroupBallot { result: m(result), predicate: mo(predicate) },
            Statement::SubgroupCollectiveOperation { op, collective_op, argument, result } => {
                Statement::SubgroupCollectiveOperation { op, collective_op, argument: m(argument), result: m(result) }
            }
            Statement::SubgroupGather { mut mode, argument, result } => {
                match &mut mode {
                    GatherMode::BroadcastFirst | GatherMode::QuadSwap(_) => {}
                    GatherMode::Broadcast(i)
                    | GatherMode::Shuffle(i)
                    | GatherMode::ShuffleDown(i)
                    | GatherMode::ShuffleUp(i)
                    | GatherMode::ShuffleXor(i)
                    | GatherMode::QuadBroadcast(i) => *i = m(*i),
                }
                Statement::SubgroupGather { mode, argument: m(argument), result: m(result) }
            }
            Statement::CooperativeStore { target, mut data } => {
                data.pointer = m(data.pointer);
                data.stride = m(data.stride);
                Statement::CooperativeStore { target: m(target), data }
            }
            Statement::RayPipelineFunction(mut func) => {
                match &mut func {
                    naga::RayPipelineFunction::TraceRay { acceleration_structure, descriptor, payload } => {
                        *acceleration_structure = m(*acceleration_structure);
                        *descriptor = m(*descriptor);
                        *payload = m(*payload);
                    }
                }
                Statement::RayPipelineFunction(func)
            }
            other @ (Statement::Break
            | Statement::Continue
            | Statement::Kill
            | Statement::ControlBarrier(_)
            | Statement::MemoryBarrier(_)) => other,
        };
        out.push(st, span);
    }
    out
}

/// An expression's operands mapped to the new arena (after naga's `compact::adjust_expression`).
fn adjust_expression(e: &mut Expression, map: &[Handle<Expression>]) {
    let a = |h: &mut Handle<Expression>| *h = map[h.index()];
    let ao = |h: &mut Option<Handle<Expression>>| {
        if let Some(h) = h {
            *h = map[h.index()];
        }
    };
    use Expression as Ex;
    match e {
        Ex::Literal(_)
        | Ex::FunctionArgument(_)
        | Ex::LocalVariable(_)
        | Ex::SubgroupBallotResult
        | Ex::RayQueryProceedResult
        | Ex::Constant(_)
        | Ex::Override(_)
        | Ex::ZeroValue(_)
        | Ex::GlobalVariable(_)
        | Ex::CallResult(_)
        | Ex::AtomicResult { .. }
        | Ex::WorkGroupUniformLoadResult { .. }
        | Ex::SubgroupOperationResult { .. } => {}
        Ex::Compose { components, .. } => components.iter_mut().for_each(a),
        Ex::Access { base, index } => {
            a(base);
            a(index);
        }
        Ex::AccessIndex { base, .. } => a(base),
        Ex::Splat { value, .. } => a(value),
        Ex::Swizzle { vector, .. } => a(vector),
        Ex::Load { pointer } => a(pointer),
        Ex::ImageSample { image, sampler, coordinate, array_index, offset, level, depth_ref, .. } => {
            a(image);
            a(sampler);
            a(coordinate);
            ao(array_index);
            ao(offset);
            ao(depth_ref);
            match level {
                SampleLevel::Auto | SampleLevel::Zero => {}
                SampleLevel::Exact(h) | SampleLevel::Bias(h) => a(h),
                SampleLevel::Gradient { x, y } => {
                    a(x);
                    a(y);
                }
            }
        }
        Ex::ImageLoad { image, coordinate, array_index, sample, level } => {
            a(image);
            a(coordinate);
            ao(array_index);
            ao(sample);
            ao(level);
        }
        Ex::ImageQuery { image, query } => {
            a(image);
            if let ImageQuery::Size { level } = query {
                ao(level);
            }
        }
        Ex::Unary { expr, .. } => a(expr),
        Ex::Binary { left, right, .. } => {
            a(left);
            a(right);
        }
        Ex::Select { condition, accept, reject } => {
            a(condition);
            a(accept);
            a(reject);
        }
        Ex::Derivative { expr, .. } => a(expr),
        Ex::Relational { argument, .. } => a(argument),
        Ex::Math { arg, arg1, arg2, arg3, .. } => {
            a(arg);
            ao(arg1);
            ao(arg2);
            ao(arg3);
        }
        Ex::As { expr, .. } => a(expr),
        Ex::ArrayLength(h) => a(h),
        Ex::RayQueryGetIntersection { query, .. } | Ex::RayQueryVertexPositions { query, .. } => a(query),
        Ex::CooperativeLoad { data, .. } => {
            a(&mut data.pointer);
            a(&mut data.stride);
        }
        Ex::CooperativeMultiplyAdd { a: x, b, c } => {
            a(x);
            a(b);
            a(c);
        }
    }
}

/// SPIR-V words: what naga marks for descriptor indexing (NonUniform decorations, its
/// capabilities and extension) taken out, which these GPUs lack; the rewrite made the indices
/// uniform where they were not.
pub fn strip_non_uniform(words: &mut Vec<u32>) {
    const EXTENSION: u32 = 10;
    const CAPABILITY: u32 = 17;
    const DECORATE: u32 = 71;
    const NON_UNIFORM: u32 = 5300;
    const DROP_CAPS: [u32; 3] = [5301, 5302, 5307]; // ShaderNonUniform, RuntimeDescriptorArray, SampledImageArrayNonUniformIndexing
    let mut out = Vec::with_capacity(words.len());
    out.extend_from_slice(&words[..5.min(words.len())]);
    let mut at = 5;
    while at < words.len() {
        let (count, op) = ((words[at] >> 16) as usize, words[at] & 0xffff);
        if count == 0 {
            return;
        }
        let ops = &words[at + 1..(at + count).min(words.len())];
        let drop = match op {
            DECORATE => ops.get(1) == Some(&NON_UNIFORM),
            CAPABILITY => ops.first().is_some_and(|c| DROP_CAPS.contains(c)),
            EXTENSION => {
                let bytes: Vec<u8> = ops.iter().flat_map(|w| w.to_le_bytes()).collect();
                bytes.starts_with(b"SPV_EXT_descriptor_indexing")
            }
            _ => false,
        };
        if !drop {
            out.extend_from_slice(&words[at..(at + count).min(words.len())]);
        }
        at += count;
    }
    *words = out;
}

static PAGED: std::sync::OnceLock<Paged> = std::sync::OnceLock::new();

/// The device has no descriptor indexing: shaders are rewritten for pages from now on.
pub fn set_paged(p: Paged) {
    let _ = PAGED.set(p);
}

pub fn paged() -> Option<Paged> {
    PAGED.get().copied()
}
