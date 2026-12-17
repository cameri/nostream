extern crate nostream_config as nc;

mod decoy {
    extern crate core as nc;
}

pub fn s() {
    let _ = nc::validate_document(1, 2);
}
