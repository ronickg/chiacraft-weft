//! chiacraft (memory-leaks, 12-06): `diag::memory()` on this machine, before and after touching
//! 256 MB, to see it is not 0 (it was on macOS) and follows what the process takes.
//! `cargo run -p weft_engine --example memory_now`
fn main() {
    let before = weft_engine::diag::memory();
    let mut v = vec![0u8; 256 << 20];
    for i in (0..v.len()).step_by(4096) {
        v[i] = 1;
    }
    let after = weft_engine::diag::memory();
    println!(
        "diag::memory: before {} ({before} B), after touching 256 MB {} ({after} B), grew {:.0} MB",
        weft_engine::diag::size(before),
        weft_engine::diag::size(after),
        (after as f64 - before as f64) / (1 << 20) as f64
    );
    std::hint::black_box(&v);
}
