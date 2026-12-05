//! chiacraft (a22-fixes, 12-05): drawing into a phone's screen the way it is mounted (surface
//! pre-rotation, `core:pre_rotate`). A phone held sideways has a screen whose own (native) way
//! round is upright; a swapchain made with `preTransform` IDENTITY there is turned by the
//! compositor every frame, which Android may do on the GPU (a whole-screen pass) and marks as
//! "client" composition. Made with the screen's `currentTransform` instead, the swapchain has the
//! native size and the game must draw turned: what this module's shaders do.
//!
//! Only pipelines drawn into the swapchain need it. Each such one gets a turned copy, made the
//! first time it is used there: its vertex entry turns the clip position it returns, and its
//! fragment entry turns `@builtin(position)` back to the picture's own pixels before the shader
//! reads it (post effects read the scene by pixel). Both are done by wrapping the entry: the
//! original becomes a plain function and a new entry of the same name calls it.
//!
//! The turns, in quarter turns clockwise as `VK_SURFACE_TRANSFORM_ROTATE_*` names them (Android's
//! pre-rotation guide rotates the projection by the same angle about z):
//! - 1 (90°): clip `(x, y)` -> `(-y, x)`; a native pixel `(px, py)` is the picture's `(py, W - px)`.
//! - 2 (180°): `(-x, -y)`; `(W - px, H - py)`.
//! - 3 (270°): `(y, -x)`; `(H - py, px)`.
//!
//! `W` and `H` are the swapchain's (native) width and height; a turned copy is made per size.

use naga::{
    Binding, BuiltIn, Expression, Function, FunctionResult, Handle, Literal, Module, ScalarKind, Span, Statement, Type, TypeInner,
    UnaryOperator,
};

/// `module` with entries `vertex` and `fragment` turned by `quarter` quarter turns for a
/// swapchain `native` pixels in size (see the module's doc).
pub fn rotate(module: &Module, vertex: &str, fragment: Option<&str>, quarter: u32, native: (u32, u32)) -> Result<Module, String> {
    let mut m = module.clone();
    let q = quarter % 4;
    if q == 0 {
        return Ok(m);
    }
    wrap(&mut m, naga::ShaderStage::Vertex, vertex, q, native)?;
    if let Some(f) = fragment {
        wrap(&mut m, naga::ShaderStage::Fragment, f, q, native)?;
    }
    Ok(m)
}

/// One entry of `module` turned (`rotate` for a single stage; checks: shadercheck2's
/// `SHADERCHECK_TURN`).
pub fn rotate_entry(module: &Module, stage: naga::ShaderStage, entry: &str, quarter: u32, native: (u32, u32)) -> Result<Module, String> {
    let mut m = module.clone();
    if !quarter.is_multiple_of(4) {
        wrap(&mut m, stage, entry, quarter % 4, native)?;
    }
    Ok(m)
}

/// Where a position is in an entry's interface: the value itself, or a member of a struct.
#[derive(Clone, Copy)]
enum At {
    Direct,
    Member(u32),
}

fn position_in(m: &Module, ty: Handle<Type>, binding: &Option<Binding>) -> Option<At> {
    if matches!(binding, Some(Binding::BuiltIn(BuiltIn::Position { .. }))) {
        return Some(At::Direct);
    }
    if let TypeInner::Struct { members, .. } = &m.types[ty].inner {
        return members
            .iter()
            .position(|mb| matches!(mb.binding, Some(Binding::BuiltIn(BuiltIn::Position { .. }))))
            .map(|i| At::Member(i as u32));
    }
    None
}

fn wrap(m: &mut Module, stage: naga::ShaderStage, entry: &str, q: u32, native: (u32, u32)) -> Result<(), String> {
    let Some(ep) = m
        .entry_points
        .iter()
        .position(|e| e.stage == stage && e.name == entry)
    else {
        return Err(format!("no {stage:?} entry {entry}"));
    };
    // The original, a plain function now: no bindings on its arguments or result.
    let mut inner = std::mem::take(&mut m.entry_points[ep].function);
    let args = inner.arguments.clone();
    let result = inner.result.clone();
    for a in &mut inner.arguments {
        a.binding = None;
    }
    if let Some(r) = &mut inner.result {
        r.binding = None;
    }
    inner.name = Some(format!("{entry}_unturned"));
    let inner = m.functions.append(inner, Span::UNDEFINED);

    let mut f = Function { name: Some(entry.to_string()), arguments: args.clone(), result: result.clone(), ..Default::default() };
    let mut call_args = Vec::with_capacity(args.len());
    for (i, a) in args.iter().enumerate() {
        let arg = f
            .expressions
            .append(Expression::FunctionArgument(i as u32), Span::UNDEFINED);
        let value = match (stage, position_in(m, a.ty, &a.binding)) {
            (naga::ShaderStage::Fragment, Some(at)) => replace_at(m, &mut f, arg, a.ty, at, |m, f, p| frag_turn(m, f, p, q, native)),
            _ => arg,
        };
        call_args.push(value);
    }
    // The turned arguments, read by the call: emitted before it (a call's result never is).
    emit_from(&mut f, 0);
    let out = result.as_ref().map(|_| {
        f.expressions
            .append(Expression::CallResult(inner), Span::UNDEFINED)
    });
    f.body
        .push(Statement::Call { function: inner, arguments: call_args, result: out }, Span::UNDEFINED);
    let ret = match (stage, out, result.as_ref()) {
        (naga::ShaderStage::Vertex, Some(out), Some(FunctionResult { ty, binding })) => {
            let at = position_in(m, *ty, binding).ok_or_else(|| format!("vertex entry {entry} returns no position"))?;
            let first = f.expressions.len();
            let v = replace_at(m, &mut f, out, *ty, at, |m, f, p| clip_turn(m, f, p, q));
            emit_from(&mut f, first);
            Some(v)
        }
        (_, out, _) => out,
    };
    f.body
        .push(Statement::Return { value: ret }, Span::UNDEFINED);
    m.entry_points[ep].function = f;
    Ok(())
}

/// `value` (of type `ty`) with its position (`at`) put through `turn`.
fn replace_at(
    m: &mut Module,
    f: &mut Function,
    value: Handle<Expression>,
    ty: Handle<Type>,
    at: At,
    turn: impl Fn(&mut Module, &mut Function, Handle<Expression>) -> Handle<Expression>,
) -> Handle<Expression> {
    match at {
        At::Direct => turn(m, f, value),
        At::Member(i) => {
            let n = match &m.types[ty].inner {
                TypeInner::Struct { members, .. } => members.len() as u32,
                _ => unreachable!(),
            };
            let mut components = Vec::with_capacity(n as usize);
            for k in 0..n {
                let c = f
                    .expressions
                    .append(Expression::AccessIndex { base: value, index: k }, Span::UNDEFINED);
                components.push(if k == i { turn(m, f, c) } else { c });
            }
            f.expressions
                .append(Expression::Compose { ty, components }, Span::UNDEFINED)
        }
    }
}

fn vec4_f32(m: &mut Module) -> Handle<Type> {
    m.types.insert(
        Type {
            name: None,
            inner: TypeInner::Vector { size: naga::VectorSize::Quad, scalar: naga::Scalar { kind: ScalarKind::Float, width: 4 } },
        },
        Span::UNDEFINED,
    )
}

/// A clip position turned: (x, y) -> (-y, x), (-x, -y) or (y, -x).
fn clip_turn(m: &mut Module, f: &mut Function, p: Handle<Expression>, q: u32) -> Handle<Expression> {
    let c = |f: &mut Function, i| {
        f.expressions
            .append(Expression::AccessIndex { base: p, index: i }, Span::UNDEFINED)
    };
    let (x, y, z, w) = (c(f, 0), c(f, 1), c(f, 2), c(f, 3));
    let neg = |f: &mut Function, e| {
        f.expressions
            .append(Expression::Unary { op: UnaryOperator::Negate, expr: e }, Span::UNDEFINED)
    };
    let (nx, ny) = match q {
        1 => (neg(f, y), x),
        2 => (neg(f, x), neg(f, y)),
        _ => (y, neg(f, x)),
    };
    let ty = vec4_f32(m);
    f.expressions
        .append(Expression::Compose { ty, components: vec![nx, ny, z, w] }, Span::UNDEFINED)
}

/// A native pixel position turned back to the picture's: (py, W - px), (W - px, H - py) or
/// (H - py, px).
fn frag_turn(m: &mut Module, f: &mut Function, p: Handle<Expression>, q: u32, native: (u32, u32)) -> Handle<Expression> {
    let c = |f: &mut Function, i| {
        f.expressions
            .append(Expression::AccessIndex { base: p, index: i }, Span::UNDEFINED)
    };
    let (px, py, z, w) = (c(f, 0), c(f, 1), c(f, 2), c(f, 3));
    let from = |f: &mut Function, size: u32, e| {
        let s = f
            .expressions
            .append(Expression::Literal(Literal::F32(size as f32)), Span::UNDEFINED);
        f.expressions
            .append(Expression::Binary { op: naga::BinaryOperator::Subtract, left: s, right: e }, Span::UNDEFINED)
    };
    let (x, y) = match q {
        1 => (py, from(f, native.0, px)),
        2 => (from(f, native.0, px), from(f, native.1, py)),
        _ => (from(f, native.1, py), px),
    };
    let ty = vec4_f32(m);
    f.expressions
        .append(Expression::Compose { ty, components: vec![x, y, z, w] }, Span::UNDEFINED)
}

/// Emits `f`'s expressions from `first` on at the end of its body (those that need it).
fn emit_from(f: &mut Function, first: usize) {
    crate::nobindless::emit(&mut f.body, &f.expressions, first);
}

/// A scissor rectangle in the picture's pixels, in the swapchain's (native) ones.
pub fn scissor(q: u32, native: (u32, u32), x: i32, y: i32, w: u32, h: u32) -> (i32, i32, u32, u32) {
    let (nw, nh) = (native.0 as i32, native.1 as i32);
    match q % 4 {
        1 => (nw - (y + h as i32), x, h, w),
        2 => (nw - (x + w as i32), nh - (y + h as i32), w, h),
        3 => (y, nh - (x + w as i32), h, w),
        _ => (x, y, w, h),
    }
}

/// A capture of the swapchain (`native` pixels, RGBA) turned back to the picture's way round.
pub fn unturn_rgba(q: u32, native: (u32, u32), rgba: &[u8]) -> (u32, u32, Vec<u8>) {
    let (nw, nh) = native;
    let q = q % 4;
    if q == 0 {
        return (nw, nh, rgba.to_vec());
    }
    let (w, h) = if q % 2 == 1 { (nh, nw) } else { (nw, nh) };
    let mut out = vec![0u8; rgba.len()];
    for y in 0..h {
        for x in 0..w {
            // The picture's pixel (x, y) sits at the native one the turn sends it to (`frag_turn`
            // read the other way: picture (x, y) = (py, W - 1 - px) at 90°, so px = W - 1 - y, py = x).
            let (px, py) = match q {
                1 => (nw - 1 - y, x),
                2 => (nw - 1 - x, nh - 1 - y),
                _ => (y, nh - 1 - x),
            };
            let s = ((py * nw + px) * 4) as usize;
            let d = ((y * w + x) * 4) as usize;
            out[d..d + 4].copy_from_slice(&rgba[s..s + 4]);
        }
    }
    (w, h, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The capture's turn undoes the shader's: a picture pixel goes to the native pixel whose
    /// turned-back position (`frag_turn`, at pixel centres) is that picture pixel again.
    #[test]
    fn capture_matches_fragment_turn() {
        let native = (6u32, 4u32);
        for q in 1..4 {
            let rgba: Vec<u8> = (0..native.0 * native.1)
                .flat_map(|i| [i as u8, 0, 0, 255])
                .collect();
            let (w, h, out) = unturn_rgba(q, native, &rgba);
            for y in 0..h {
                for x in 0..w {
                    let i = out[((y * w + x) * 4) as usize] as u32;
                    let (px, py) = (i % native.0, i / native.0);
                    let (cx, cy) = (px as f32 + 0.5, py as f32 + 0.5);
                    let (lx, ly) = match q {
                        1 => (cy, native.0 as f32 - cx),
                        2 => (native.0 as f32 - cx, native.1 as f32 - cy),
                        _ => (native.1 as f32 - cy, cx),
                    };
                    assert_eq!((lx, ly), (x as f32 + 0.5, y as f32 + 0.5), "q {q}");
                }
            }
        }
    }

    /// A scissor turned covers the native pixels of the picture's rectangle.
    #[test]
    fn scissor_covers_its_pixels() {
        let native = (6u32, 4u32);
        for q in 1..4 {
            let (lw, lh) = if q % 2 == 1 { (native.1, native.0) } else { native };
            let (x, y, w, h) = (1, 2, 2, 3);
            assert!(x + w <= lw as i32 && y + h <= lh as i32);
            let (sx, sy, sw, sh) = scissor(q, native, x, y, w as u32, h as u32);
            let rgba: Vec<u8> = (0..native.0 * native.1)
                .flat_map(|i| {
                    let (px, py) = ((i % native.0) as i32, (i / native.0) as i32);
                    let inside = px >= sx && px < sx + sw as i32 && py >= sy && py < sy + sh as i32;
                    [u8::from(inside), 0, 0, 0]
                })
                .collect();
            let (w2, _, out) = unturn_rgba(q, native, &rgba);
            for (i, px) in out.chunks_exact(4).enumerate() {
                let (lx, ly) = ((i as u32 % w2) as i32, (i as u32 / w2) as i32);
                let want = lx >= x && lx < x + w && ly >= y && ly < y + h;
                assert_eq!(px[0] == 1, want, "q {q} at {lx},{ly}");
            }
        }
    }
}
