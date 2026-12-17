pub fn s(merged: &serde_yaml::Value, defaults: &serde_yaml::Value) {
    let _ = nostream_config::r#validate_document(merged, defaults);
}
