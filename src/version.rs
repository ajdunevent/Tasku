fn numbers(version: &str) -> Option<Vec<u64>> {
    let release = version
        .split_once('-')
        .map_or(version, |(release, _)| release);
    let mut numbers = release
        .split('.')
        .map(|part| part.parse().ok())
        .collect::<Option<Vec<u64>>>()?;
    while numbers.last() == Some(&0) {
        numbers.pop();
    }
    Some(numbers)
}

/// Services before 0.1.6 report no version. Versions that differ only by
/// suffix have no order, so neither is older.
pub fn is_older(service: Option<&str>, window: &str) -> bool {
    let Some(service) = service else { return true };
    match (numbers(service), numbers(window)) {
        (Some(service), Some(window)) => service < window,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::is_older;

    #[test]
    fn compares_numbers_in_order() {
        assert!(is_older(Some("0.1.9"), "0.1.10"));
        assert!(!is_older(Some("0.1.10"), "0.1.9"));
        assert!(is_older(Some("0.9.9"), "1.0.0"));
        assert!(!is_older(Some("0.2.0"), "0.1.99"));
    }

    #[test]
    fn leaves_an_equal_version_alone() {
        assert!(!is_older(Some("0.1.8"), "0.1.8"));
        assert!(!is_older(Some("0.2"), "0.2.0"));
        assert!(!is_older(Some("0.2.0"), "0.2"));
    }

    #[test]
    fn an_unreported_version_is_older() {
        assert!(is_older(None, "0.1.8"));
    }

    #[test]
    fn a_different_length_still_compares() {
        assert!(is_older(Some("0.2"), "0.2.1"));
        assert!(!is_older(Some("0.2.1"), "0.2"));
    }

    #[test]
    fn a_suffix_alone_gives_no_order() {
        assert!(!is_older(Some("0.1.8-1ba19d7"), "0.1.8-9caebd4"));
        assert!(!is_older(Some("0.1.8-9caebd4"), "0.1.8-1ba19d7"));
        assert!(!is_older(Some("0.1.8"), "0.1.8-1ba19d7"));
        assert!(!is_older(Some("0.1.8-1ba19d7"), "0.1.8"));
    }

    #[test]
    fn numbers_decide_despite_a_suffix() {
        assert!(is_older(Some("0.1.9-1ba19d7"), "0.1.10"));
        assert!(!is_older(Some("0.1.10-1ba19d7"), "0.1.9-9caebd4"));
    }

    #[test]
    fn leaves_an_unreadable_version_alone() {
        for service in ["", "devel", "0.1.x", "0..1"] {
            assert!(!is_older(Some(service), "0.1.8"), "{service}");
        }
        assert!(!is_older(Some("0.1.8"), "devel"));
    }
}
