//! chiacraft (cpu-terrain, 12-06): terrain expressions compiled for the CPU. The engine's
//! `server::terrain::Expr::eval` interprets a postfix program step by step over a stack (a `match`
//! per step); here the same program is rebuilt as a tree, the parts whose inputs are all known
//! (constants, and with the seed known, the seeds of noise) worked out once, and the rest turned
//! into nested closures, one per node, each knowing its operation and its children. The method is
//! the compiled density functions of C2ME (reports/c2me-study.md, shortlist #3b; method only, no
//! code), the CPU side of the GPU's compiled terrain (`client/terrain_compile.rs`).
//!
//! Exact by construction: every node does the interpreter's integer operation on the same inputs
//! (`fixed`'s functions), so a compiled expression gives the interpreter's value bit for bit.
//!
//! Two ways to run one: `Compiled::eval` (one point, as `Expr::eval`) and `Compiled::batch`
//! (many points of a cube column at once: each node works through all of them before the next,
//! so the dispatch is paid once a node, not once a node a point).

use crate::fixed::{div_floor, erode, fbm, fbm_grid, ramp, seed32, site};

/// The largest factor of a product, so it fits 32 bits (the interpreter's `MUL_LIMIT`).
const MUL_LIMIT: i32 = 46340;

/// The points of a batch at most: a cube column's columns.
pub const LANES: usize = 256;

/// One step of the postfix program, decoded (the caller maps its own step kinds onto these).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Op {
    Const(i32),
    X,
    Z,
    /// A field's value, by index.
    Field(usize),
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Min,
    Max,
    Abs,
    Ramp(i32, i32),
    /// Pops z then x. `salt` is mixed with the seed (`seed32`).
    Noise {
        salt: u64,
        scale: i32,
        octaves: u32,
    },
    Site {
        salt: u64,
        spacing: i32,
        chance: i32,
        radius: i32,
    },
    /// Pops height, z, x.
    Erode {
        salt: u64,
        scale: i32,
        strength: i32,
        gully: i32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Bin {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Min,
    Max,
}

#[inline(always)]
fn bin(k: Bin, l: i32, r: i32) -> i32 {
    match k {
        Bin::Add => l.wrapping_add(r),
        Bin::Sub => l.wrapping_sub(r),
        Bin::Mul => (l.clamp(-MUL_LIMIT, MUL_LIMIT) * r.clamp(-MUL_LIMIT, MUL_LIMIT)) >> 12,
        Bin::Div if r == 0 => 0,
        Bin::Div => l.wrapping_div(r),
        Bin::Rem => div_floor(l, r.max(1)).1,
        Bin::Min => l.min(r),
        Bin::Max => l.max(r),
    }
}

#[derive(Clone, Debug)]
enum Node {
    Const(i32),
    X,
    Z,
    Field(usize),
    Abs(Box<Node>),
    Ramp(Box<Node>, i32, i32),
    Bin(Bin, Box<Node>, Box<Node>),
    /// Seed already mixed (`seed32(seed, salt)`).
    Noise(u32, i32, u32, Box<Node>, Box<Node>),
    Site(u32, i32, i32, i32, Box<Node>, Box<Node>),
    Erode(u32, i32, i32, i32, Box<Node>, Box<Node>, Box<Node>),
}

impl Node {
    fn konst(&self) -> Option<i32> {
        match self {
            Node::Const(v) => Some(*v),
            _ => None,
        }
    }

    fn fields(&self, out: &mut u64) {
        match self {
            Node::Field(i) => *out |= 1u64 << (*i).min(63),
            Node::Const(_) | Node::X | Node::Z => {}
            Node::Abs(a) | Node::Ramp(a, ..) => a.fields(out),
            Node::Bin(_, a, b) | Node::Noise(.., a, b) | Node::Site(.., a, b) => {
                a.fields(out);
                b.fields(out);
            }
            Node::Erode(.., a, b, c) => {
                a.fields(out);
                b.fields(out);
                c.fields(out);
            }
        }
    }

    /// Constants folded: a node whose inputs are all constants becomes its value.
    fn folded(self) -> Node {
        match self {
            Node::Abs(a) => match a.folded() {
                Node::Const(v) => Node::Const(v.wrapping_abs()),
                a => Node::Abs(Box::new(a)),
            },
            Node::Ramp(a, f, t) => match a.folded() {
                Node::Const(v) => Node::Const(ramp(v, f, t)),
                a => Node::Ramp(Box::new(a), f, t),
            },
            Node::Bin(k, a, b) => {
                let (a, b) = (a.folded(), b.folded());
                match (a.konst(), b.konst()) {
                    (Some(l), Some(r)) => Node::Const(bin(k, l, r)),
                    // x + 0, x - 0: the same value (wrapping by 0 changes nothing).
                    (None, Some(0)) if matches!(k, Bin::Add | Bin::Sub) => a,
                    (Some(0), None) if k == Bin::Add => b,
                    _ => Node::Bin(k, Box::new(a), Box::new(b)),
                }
            }
            Node::Noise(s, sc, o, x, z) => {
                let (x, z) = (x.folded(), z.folded());
                match (x.konst(), z.konst()) {
                    (Some(x), Some(z)) => Node::Const(fbm(s, x, z, sc, o)),
                    _ => Node::Noise(s, sc, o, Box::new(x), Box::new(z)),
                }
            }
            Node::Site(s, a, b, c, x, z) => {
                let (x, z) = (x.folded(), z.folded());
                match (x.konst(), z.konst()) {
                    (Some(x), Some(z)) => Node::Const(site(s, x, z, a, b, c)),
                    _ => Node::Site(s, a, b, c, Box::new(x), Box::new(z)),
                }
            }
            Node::Erode(s, a, b, c, x, z, h) => {
                let (x, z, h) = (x.folded(), z.folded(), h.folded());
                match (x.konst(), z.konst(), h.konst()) {
                    (Some(x), Some(z), Some(h)) => Node::Const(erode(s, x, z, h, a, b, c)),
                    _ => Node::Erode(s, a, b, c, Box::new(x), Box::new(z), Box::new(h)),
                }
            }
            n => n,
        }
    }
}

/// The postfix program as a tree; `None` when it doesn't leave exactly one value (the
/// interpreter's checks refuse those first).
fn tree(ops: &[Op], seed: u64) -> Option<Node> {
    let mut st: Vec<Node> = Vec::with_capacity(16);
    for op in ops {
        let n = match *op {
            Op::Const(v) => Node::Const(v),
            Op::X => Node::X,
            Op::Z => Node::Z,
            Op::Field(i) => Node::Field(i),
            Op::Abs => Node::Abs(Box::new(st.pop()?)),
            Op::Ramp(f, t) => Node::Ramp(Box::new(st.pop()?), f, t),
            Op::Noise { salt, scale, octaves } => {
                let z = st.pop()?;
                let x = st.pop()?;
                Node::Noise(seed32(seed, salt), scale, octaves, Box::new(x), Box::new(z))
            }
            Op::Site { salt, spacing, chance, radius } => {
                let z = st.pop()?;
                let x = st.pop()?;
                Node::Site(seed32(seed, salt), spacing, chance, radius, Box::new(x), Box::new(z))
            }
            Op::Erode { salt, scale, strength, gully } => {
                let h = st.pop()?;
                let z = st.pop()?;
                let x = st.pop()?;
                Node::Erode(seed32(seed, salt), scale, strength, gully, Box::new(x), Box::new(z), Box::new(h))
            }
            op => {
                let r = st.pop()?;
                let l = st.pop()?;
                let k = match op {
                    Op::Add => Bin::Add,
                    Op::Sub => Bin::Sub,
                    Op::Mul => Bin::Mul,
                    Op::Div => Bin::Div,
                    Op::Rem => Bin::Rem,
                    Op::Min => Bin::Min,
                    _ => Bin::Max,
                };
                Node::Bin(k, Box::new(l), Box::new(r))
            }
        };
        st.push(n);
    }
    (st.len() == 1).then(|| st.pop()).flatten()
}

type One = Box<dyn Fn(&[i32], i32, i32) -> i32 + Send + Sync>;

/// The points a batch works on: `idx` picks them from the cube column's 256 (`xs`, `zs` and each
/// field's values, `fields[k][i]`); results come out in `idx`'s order.
pub struct Batch<'a> {
    pub xs: &'a [i32; LANES],
    pub zs: &'a [i32; LANES],
    pub fields: &'a [[i32; LANES]],
    pub idx: &'a [u8],
    /// When the 256 points are the grid (`x0 + (i % 16) * step`, `z0 + (i / 16) * step`) (a cube
    /// column's columns): `xs` and `zs` hold the same, and noise of the position is worked out
    /// for the grid at once (`fixed::fbm_grid`).
    pub grid: Option<(i32, i32, i32)>,
}

type Many = Box<dyn Fn(&Batch, &mut [i32]) + Send + Sync>;

/// One point's closure for node `n`.
fn one(n: Node) -> One {
    match n {
        Node::Const(v) => Box::new(move |_, _, _| v),
        Node::X => Box::new(|_, x, _| x),
        Node::Z => Box::new(|_, _, z| z),
        Node::Field(i) => Box::new(move |f, _, _| f[i]),
        Node::Abs(a) => {
            let a = one(*a);
            Box::new(move |f, x, z| a(f, x, z).wrapping_abs())
        }
        Node::Ramp(a, lo, hi) => {
            let a = one(*a);
            Box::new(move |f, x, z| ramp(a(f, x, z), lo, hi))
        }
        Node::Bin(k, a, b) => {
            // The operation chosen here, so each closure does one; a constant right side inline.
            macro_rules! by_kind {
                ($l:ident, $r:ident, $e:expr) => {
                    match k {
                        Bin::Add => {
                            let k = Bin::Add;
                            $e(k)
                        }
                        Bin::Sub => {
                            let k = Bin::Sub;
                            $e(k)
                        }
                        Bin::Mul => {
                            let k = Bin::Mul;
                            $e(k)
                        }
                        Bin::Div => {
                            let k = Bin::Div;
                            $e(k)
                        }
                        Bin::Rem => {
                            let k = Bin::Rem;
                            $e(k)
                        }
                        Bin::Min => {
                            let k = Bin::Min;
                            $e(k)
                        }
                        Bin::Max => {
                            let k = Bin::Max;
                            $e(k)
                        }
                    }
                };
            }
            match b.konst() {
                Some(r) => {
                    let a = one(*a);
                    by_kind!(a, r, |k| -> One { Box::new(move |f: &[i32], x, z| bin(k, a(f, x, z), r)) })
                }
                None => {
                    let (a, b) = (one(*a), one(*b));
                    by_kind!(a, b, |k| -> One { Box::new(move |f: &[i32], x, z| bin(k, a(f, x, z), b(f, x, z))) })
                }
            }
        }
        Node::Noise(s, sc, o, nx, nz) => {
            // The column's own position (most noise): no closures for the coordinates.
            if matches!((&*nx, &*nz), (Node::X, Node::Z)) {
                return Box::new(move |_, x, z| fbm(s, x, z, sc, o));
            }
            let (nx, nz) = (one(*nx), one(*nz));
            Box::new(move |f, x, z| fbm(s, nx(f, x, z), nz(f, x, z), sc, o))
        }
        Node::Site(s, a, b, c, nx, nz) => {
            let (nx, nz) = (one(*nx), one(*nz));
            Box::new(move |f, x, z| site(s, nx(f, x, z), nz(f, x, z), a, b, c))
        }
        Node::Erode(s, a, b, c, nx, nz, nh) => {
            let (nx, nz, nh) = (one(*nx), one(*nz), one(*nh));
            Box::new(move |f, x, z| erode(s, nx(f, x, z), nz(f, x, z), nh(f, x, z), a, b, c))
        }
    }
}

/// A batch's closure for node `n`: writes its value at each of the batch's points into `out`
/// (`out.len() == idx.len()`).
fn many(n: Node) -> Many {
    match n {
        Node::Const(v) => Box::new(move |_, out| out.fill(v)),
        Node::X => Box::new(|b, out| {
            for (o, &i) in out.iter_mut().zip(b.idx) {
                *o = b.xs[i as usize];
            }
        }),
        Node::Z => Box::new(|b, out| {
            for (o, &i) in out.iter_mut().zip(b.idx) {
                *o = b.zs[i as usize];
            }
        }),
        Node::Field(k) => Box::new(move |b, out| {
            let f = &b.fields[k];
            for (o, &i) in out.iter_mut().zip(b.idx) {
                *o = f[i as usize];
            }
        }),
        Node::Abs(a) => {
            let a = many(*a);
            Box::new(move |b, out| {
                a(b, out);
                for o in out.iter_mut() {
                    *o = o.wrapping_abs();
                }
            })
        }
        Node::Ramp(a, lo, hi) => {
            let a = many(*a);
            Box::new(move |b, out| {
                a(b, out);
                for o in out.iter_mut() {
                    *o = ramp(*o, lo, hi);
                }
            })
        }
        Node::Bin(k, a, r) => {
            macro_rules! by_kind {
                ($e:expr) => {
                    match k {
                        Bin::Add => {
                            let k = Bin::Add;
                            $e(k)
                        }
                        Bin::Sub => {
                            let k = Bin::Sub;
                            $e(k)
                        }
                        Bin::Mul => {
                            let k = Bin::Mul;
                            $e(k)
                        }
                        Bin::Div => {
                            let k = Bin::Div;
                            $e(k)
                        }
                        Bin::Rem => {
                            let k = Bin::Rem;
                            $e(k)
                        }
                        Bin::Min => {
                            let k = Bin::Min;
                            $e(k)
                        }
                        Bin::Max => {
                            let k = Bin::Max;
                            $e(k)
                        }
                    }
                };
            }
            match r.konst() {
                Some(c) => {
                    let a = many(*a);
                    by_kind!(|k| -> Many {
                        Box::new(move |b: &Batch, out: &mut [i32]| {
                            a(b, out);
                            for o in out.iter_mut() {
                                *o = bin(k, *o, c);
                            }
                        })
                    })
                }
                None => {
                    let (a, r) = (many(*a), many(*r));
                    by_kind!(|k| -> Many {
                        Box::new(move |b: &Batch, out: &mut [i32]| {
                            a(b, out);
                            let mut t = [0i32; LANES];
                            let t = &mut t[..out.len()];
                            r(b, t);
                            for (o, &v) in out.iter_mut().zip(t.iter()) {
                                *o = bin(k, *o, v);
                            }
                        })
                    })
                }
            }
        }
        Node::Noise(s, sc, o, nx, nz) => {
            if matches!((&*nx, &*nz), (Node::X, Node::Z)) {
                return Box::new(move |b, out| {
                    // On a cube column's grid, the whole grid at once when enough of it is asked
                    // (`fbm_grid` shares the lattice work between its points).
                    if let Some((x0, z0, step)) = b.grid.filter(|_| out.len() * 4 >= LANES) {
                        let mut g = [0i32; LANES];
                        fbm_grid(s, x0, z0, step, 16, 16, sc, o, &mut g);
                        for (v, &i) in out.iter_mut().zip(b.idx) {
                            *v = g[i as usize];
                        }
                        return;
                    }
                    for (v, &i) in out.iter_mut().zip(b.idx) {
                        *v = fbm(s, b.xs[i as usize], b.zs[i as usize], sc, o);
                    }
                });
            }
            let (nx, nz) = (many(*nx), many(*nz));
            Box::new(move |b, out| {
                let n = out.len();
                let mut zs = [0i32; LANES];
                nx(b, out);
                nz(b, &mut zs[..n]);
                for (v, &z) in out.iter_mut().zip(zs.iter()) {
                    *v = fbm(s, *v, z, sc, o);
                }
            })
        }
        Node::Site(s, a, c, r, nx, nz) => {
            let (nx, nz) = (many(*nx), many(*nz));
            Box::new(move |b, out| {
                let n = out.len();
                let mut zs = [0i32; LANES];
                nx(b, out);
                nz(b, &mut zs[..n]);
                for (v, &z) in out.iter_mut().zip(zs.iter()) {
                    *v = site(s, *v, z, a, c, r);
                }
            })
        }
        Node::Erode(s, a, c, r, nx, nz, nh) => {
            let (nx, nz, nh) = (many(*nx), many(*nz), many(*nh));
            Box::new(move |b, out| {
                let n = out.len();
                let (mut zs, mut hs) = ([0i32; LANES], [0i32; LANES]);
                nx(b, out);
                nz(b, &mut zs[..n]);
                nh(b, &mut hs[..n]);
                for ((v, &z), &h) in out.iter_mut().zip(zs.iter()).zip(hs.iter()) {
                    *v = erode(s, *v, z, h, a, c, r);
                }
            })
        }
    }
}

/// An expression compiled for one seed.
pub struct Compiled {
    one: One,
    many: Many,
    /// Its value everywhere when it folded to a constant.
    pub constant: Option<i32>,
    /// The fields it reads, as bits (index 63 for any at 63 or above).
    pub reads: u64,
}

impl Compiled {
    /// `ops` compiled for `seed`; an empty or broken program is 0 everywhere, as the
    /// interpreter's.
    pub fn new(ops: &[Op], seed: u64) -> Compiled {
        let node = tree(ops, seed).map_or(Node::Const(0), Node::folded);
        let mut reads = 0;
        node.fields(&mut reads);
        Compiled { constant: node.konst(), reads, one: one(node.clone()), many: many(node) }
    }

    /// Its value at (`x`, `z`) given the fields' values (`Expr::eval`'s).
    #[inline]
    pub fn eval(&self, fields: &[i32], x: i32, z: i32) -> i32 {
        (self.one)(fields, x, z)
    }

    /// Its value at each of `b`'s points, into `out` (as long as `b.idx`).
    #[inline]
    pub fn batch(&self, b: &Batch, out: &mut [i32]) {
        debug_assert_eq!(out.len(), b.idx.len());
        (self.many)(b, out)
    }
}

/// Every one of the 256 points, in order (a whole cube column's batch).
pub static ALL: [u8; LANES] = {
    let mut a = [0u8; LANES];
    let mut i = 0;
    while i < LANES {
        a[i] = i as u8;
        i += 1;
    }
    a
};

#[cfg(test)]
mod tests {
    use super::*;

    /// The interpreter (`server::terrain::Expr::eval`), over `Op`s.
    fn interp(ops: &[Op], fields: &[i32], seed: u64, x: i32, z: i32) -> i32 {
        let mut st = Vec::new();
        for op in ops {
            let v = match *op {
                Op::Const(v) => v,
                Op::X => x,
                Op::Z => z,
                Op::Field(i) => fields[i],
                Op::Abs => st.pop().unwrap_or(0i32).wrapping_abs(),
                Op::Ramp(f, t) => ramp(st.pop().unwrap(), f, t),
                Op::Noise { salt, scale, octaves } => {
                    let z = st.pop().unwrap();
                    let x = st.pop().unwrap();
                    fbm(seed32(seed, salt), x, z, scale, octaves)
                }
                Op::Site { salt, spacing, chance, radius } => {
                    let z = st.pop().unwrap();
                    let x = st.pop().unwrap();
                    site(seed32(seed, salt), x, z, spacing, chance, radius)
                }
                Op::Erode { salt, scale, strength, gully } => {
                    let h = st.pop().unwrap();
                    let z = st.pop().unwrap();
                    let x = st.pop().unwrap();
                    erode(seed32(seed, salt), x, z, h, scale, strength, gully)
                }
                op => {
                    let r = st.pop().unwrap();
                    let l = st.pop().unwrap();
                    let k = match op {
                        Op::Add => Bin::Add,
                        Op::Sub => Bin::Sub,
                        Op::Mul => Bin::Mul,
                        Op::Div => Bin::Div,
                        Op::Rem => Bin::Rem,
                        Op::Min => Bin::Min,
                        _ => Bin::Max,
                    };
                    bin(k, l, r)
                }
            };
            st.push(v);
        }
        st.pop().unwrap_or(0)
    }

    #[test]
    fn compiled_matches_interpreter() {
        let noise = |salt| Op::Noise { salt, scale: 300 * 16, octaves: 3 };
        let ops = vec![
            Op::X,
            Op::Z,
            noise(7),
            Op::Field(0),
            Op::Mul,
            Op::Const(3),
            Op::Const(4),
            Op::Add,
            Op::Add,
            Op::X,
            Op::Z,
            Op::Site { salt: 9, spacing: 200 * 16, chance: 2048, radius: 30 * 16 },
            Op::Ramp(8192, 0),
            Op::Max,
            Op::Field(1),
            Op::Abs,
            Op::Sub,
            Op::Const(5),
            Op::Rem,
        ];
        let c = Compiled::new(&ops, 42);
        let (mut xs, mut zs) = ([0i32; LANES], [0i32; LANES]);
        let mut fields = vec![[0i32; LANES]; 2];
        for i in 0..LANES {
            xs[i] = (i as i32 % 16 - 300) * 16;
            zs[i] = (i as i32 / 16 + 77) * 16;
            fields[0][i] = i as i32 * 31 - 4000;
            fields[1][i] = -(i as i32) * 17;
        }
        let mut out = [0i32; LANES];
        c.batch(&Batch { xs: &xs, zs: &zs, fields: &fields, idx: &ALL, grid: Some((-300 * 16, 77 * 16, 16)) }, &mut out);
        for i in 0..LANES {
            let f = [fields[0][i], fields[1][i]];
            let want = interp(&ops, &f, 42, xs[i], zs[i]);
            assert_eq!(c.eval(&f, xs[i], zs[i]), want);
            assert_eq!(out[i], want);
        }
    }
}
