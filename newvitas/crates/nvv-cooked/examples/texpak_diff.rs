//! Lists the textures that differ between two cooked folders' texture packs: the key, the
//! sizes, and the DDS header's width and format code (for finding what a rerun of a step changed).
//! Usage: texpak_diff <cooked dir A> <cooked dir B>
fn header(b: &[u8]) -> String {
    if b.len() < 128 {
        return format!("{} bytes", b.len());
    }
    let w = u32::from_le_bytes(b[16..20].try_into().unwrap());
    let four = String::from_utf8_lossy(&b[84..88]).to_string();
    format!("{w}px {four}")
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (pa, pb) = (nvv_cooked::texpak::pack(std::path::Path::new(&a[0])).expect("A"), nvv_cooked::texpak::pack(std::path::Path::new(&a[1])).expect("B"));
    let mut n = 0;
    for e in pa.in_order() {
        let Some(f) = pb.find(e.key) else {
            println!("{:016x} only in A", e.key);
            continue;
        };
        let (x, y) = (pa.read_entry(e).unwrap_or_default(), pb.read_entry(f).unwrap_or_default());
        let (x, y) = (nvv_cooked::unpack(&x).map(|c| c.into_owned()).unwrap_or(x), nvv_cooked::unpack(&y).map(|c| c.into_owned()).unwrap_or(y));
        if x != y {
            n += 1;
            println!("{:016x} A {} B {}", e.key, header(&x), header(&y));
        }
    }
    eprintln!("{n} differ");
}
