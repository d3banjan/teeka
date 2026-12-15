use teeka_settings::{KEYS, key};

#[test]
fn dedupe_cutoff_is_a_ratio_starting_at_0_34() {
    let k = key("dedupe.similarity_cutoff").unwrap();
    assert_eq!(k.default, 0.34);
    assert_eq!((k.min, k.max), (0.0, 1.0));
    assert!(!k.help.is_empty());
}

#[test]
fn unknown_key_is_none() {
    assert!(key("dedupe.nope").is_none());
}

#[test]
fn check_refuses_out_of_range_and_non_finite() {
    let k = key("dedupe.similarity_cutoff").unwrap();
    assert_eq!(k.check(0.5), Ok(()));
    assert_eq!(k.check(0.0), Ok(()));
    assert_eq!(k.check(1.0), Ok(()));
    assert!(k.check(1.01).is_err());
    assert!(k.check(-0.1).is_err());
    assert!(k.check(f64::NAN).is_err());
}

#[test]
fn every_default_is_in_range_and_names_are_unique() {
    for (i, k) in KEYS.iter().enumerate() {
        assert_eq!(k.check(k.default), Ok(()), "{}", k.name);
        assert!(KEYS[i + 1..].iter().all(|o| o.name != k.name), "{}", k.name);
    }
}
