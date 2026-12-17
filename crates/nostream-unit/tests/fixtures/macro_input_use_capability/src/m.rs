macro_rules! ignore { ($($t:tt)*) => {} }

ignore! { use harmless }

pub fn f() {
    let _ = nostream_storage::repositories::DeliveryLogFilters::default();
}
