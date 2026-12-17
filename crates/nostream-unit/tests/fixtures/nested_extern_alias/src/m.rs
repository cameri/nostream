mod decoy {
    extern crate core as std;
}

pub fn s() {
    let _ = std::fs::write("path", b"contents");
}
