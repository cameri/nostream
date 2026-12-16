mod outer {
    extern crate core as std;

    mod inner {
        pub fn s() {
            let _ = std::fs::read("x");
        }
    }
}
