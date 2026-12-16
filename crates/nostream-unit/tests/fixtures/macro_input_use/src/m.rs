macro_rules! ignore { ($($t:tt)*) => {} }

ignore! { use harmless }

pub fn f() {
    let _ = std::fs::write("x", b"x");
}
