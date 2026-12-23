use fixpack_core::domain::version::{parse_fabric_range, parse_maven_range};

#[test]
fn maven_interval_and_bounds() {
    let range = parse_maven_range("[1.20.1,1.21)");
    assert_eq!(range.matches("1.20.1"), Some(true));
    assert_eq!(range.matches("1.20.4"), Some(true));
    assert_eq!(range.matches("1.20"), Some(false));
    assert_eq!(range.matches("1.21"), Some(false));
    assert_eq!(range.matches("1.21.1"), Some(false));
}

#[test]
fn maven_open_upper_bound_and_exact() {
    assert_eq!(parse_maven_range("[21.1,)").matches("21.1.65"), Some(true));
    assert_eq!(parse_maven_range("[21.1,)").matches("21.0.9"), Some(false));
    assert_eq!(parse_maven_range("[1.0]").matches("1.0.0"), Some(true));
    assert_eq!(parse_maven_range("[1.0]").matches("1.0.1"), Some(false));
    assert_eq!(parse_maven_range("(,2.0]").matches("2.0"), Some(true));
    assert_eq!(parse_maven_range("(,2.0]").matches("2.1"), Some(false));
}

#[test]
fn maven_unions_any_and_bare() {
    let union = parse_maven_range("[1.0,2.0),[3.0,4.0)");
    assert_eq!(union.matches("1.5"), Some(true));
    assert_eq!(union.matches("2.5"), Some(false));
    assert_eq!(union.matches("3.5"), Some(true));

    assert_eq!(parse_maven_range("*").matches("anything"), Some(true));
    assert_eq!(parse_maven_range("").matches("1.0"), Some(true));

    // Maven soft requirement (bare version, no brackets) accepts any version.
    let soft = parse_maven_range("1.0");
    assert_eq!(soft.matches("1.0"), Some(true));
    assert_eq!(soft.matches("1.5"), Some(true));
    assert_eq!(soft.matches("0.9"), Some(true));
    assert_eq!(
        parse_maven_range(">=1.21 <=1.21.1").matches("1.21.1"),
        Some(true)
    );
}

#[test]
fn maven_hyphen_qualifiers_and_prereleases() {
    let beta = parse_maven_range("[21-beta,)");
    assert_eq!(beta.matches("21.1.268"), Some(true));
    assert_eq!(beta.matches("20.6.0"), Some(false));

    let prefixed = parse_maven_range("[1.21-2.29.33,)");
    assert_eq!(prefixed.matches("1.21.1-3.9.6"), Some(true));
    assert_eq!(prefixed.matches("1.21-2.29.33"), Some(true));
    assert_eq!(prefixed.matches("1.20-2.0.0"), Some(false));

    assert_eq!(parse_maven_range("[21.1,)").matches("21.1.65"), Some(true));
    assert_eq!(parse_maven_range("[21.1,)").matches("21.0.9"), Some(false));
    assert_eq!(
        parse_maven_range("[21.1,)").matches("21.1.0-beta"),
        Some(false)
    );
    assert_eq!(
        parse_maven_range("(21.1-alpha,)").matches("21.1-beta"),
        Some(true)
    );
    assert_eq!(parse_maven_range("[1.0]").matches("1.0.0"), Some(true));

    // Zero lower bound and prerelease upper bounds from real mods.
    let fd = parse_maven_range("[0,1.3.0)");
    assert_eq!(fd.matches("1.3.4"), Some(false));
    assert_eq!(fd.matches("1.2.9"), Some(true));
    let sodium = parse_maven_range("[0,0.8.12-beta.1)");
    assert_eq!(sodium.matches("0.8.13+mc1.21.1"), Some(false));
    assert_eq!(sodium.matches("0.8.12-beta.1"), Some(false));
    assert_eq!(sodium.matches("0.8.11"), Some(true));
}

#[test]
fn maven_malformed_is_unparsed() {
    assert_eq!(parse_maven_range("[1.0").matches("1.0"), None);
    assert_eq!(parse_maven_range("(1.0]").matches("1.0"), None);
}

#[test]
fn fabric_comparators_and_conjunctions() {
    let range = parse_fabric_range(">=1.20.1 <1.21");
    assert_eq!(range.matches("1.20.1"), Some(true));
    assert_eq!(range.matches("1.20.9"), Some(true));
    assert_eq!(range.matches("1.20"), Some(false));
    assert_eq!(range.matches("1.21"), Some(false));
}

#[test]
fn fabric_caret_and_tilde() {
    let tilde = parse_fabric_range("~1.20.1");
    assert_eq!(tilde.matches("1.20.1"), Some(true));
    assert_eq!(tilde.matches("1.20.5"), Some(true));
    assert_eq!(tilde.matches("1.20"), Some(false));
    assert_eq!(tilde.matches("1.21"), Some(false));

    let zero_caret = parse_fabric_range("^0.15.0");
    assert_eq!(zero_caret.matches("0.15.0"), Some(true));
    assert_eq!(zero_caret.matches("0.15.9"), Some(true));
    assert_eq!(zero_caret.matches("0.16.0"), Some(false));

    let major_caret = parse_fabric_range("^1.2.3");
    assert_eq!(major_caret.matches("1.9.0"), Some(true));
    assert_eq!(major_caret.matches("2.0.0"), Some(false));
}

#[test]
fn fabric_wildcards_or_and_not_equal() {
    let wildcard = parse_fabric_range("1.20.x");
    assert_eq!(wildcard.matches("1.20.1"), Some(true));
    assert_eq!(wildcard.matches("1.21.0"), Some(false));

    let either = parse_fabric_range(">=1.0 || <0.5");
    assert_eq!(either.matches("1.2"), Some(true));
    assert_eq!(either.matches("0.4"), Some(true));
    assert_eq!(either.matches("0.7"), Some(false));

    let not_equal = parse_fabric_range("!=1.0");
    assert_eq!(not_equal.matches("1.0"), Some(false));
    assert_eq!(not_equal.matches("1.1"), Some(true));

    assert_eq!(parse_fabric_range("*").matches("anything"), Some(true));
    assert_eq!(parse_fabric_range("").matches("1.0"), Some(true));
}

#[test]
fn fabric_malformed_is_unparsed() {
    assert_eq!(parse_fabric_range(">=").matches("1.0"), None);
    assert_eq!(parse_fabric_range(">=1.0 <").matches("1.0"), None);
    assert_eq!(parse_fabric_range(">=1.0.0").matches(""), None);
}

#[test]
fn version_ordering_quirks() {
    let zero_padded = parse_fabric_range("=1.0");
    assert_eq!(zero_padded.matches("1.0.0"), Some(true));

    let release = parse_fabric_range(">=1.0.0");
    assert_eq!(release.matches("1.0.0"), Some(true));
    assert_eq!(release.matches("1.0.0-alpha"), Some(false));
    assert_eq!(release.matches("1.0.0+build.5"), Some(true));

    let tilde_mc = parse_fabric_range("~1.21");
    assert_eq!(tilde_mc.matches("1.21.1"), Some(true));
    assert_eq!(tilde_mc.matches("1.22"), Some(false));
}

#[test]
fn fabric_caret_tilde_trailing_zeroes_and_overflow() {
    let tilde_patch = parse_fabric_range("~1.0.0");
    assert_eq!(tilde_patch.matches("1.0.5"), Some(true));
    assert_eq!(tilde_patch.matches("1.1.0"), Some(false));

    let tilde_minor = parse_fabric_range("~1.0");
    assert_eq!(tilde_minor.matches("1.0.9"), Some(true));
    assert_eq!(tilde_minor.matches("1.1.0"), Some(false));

    let tilde_pre = parse_fabric_range("~1.0.0-beta");
    assert_eq!(tilde_pre.matches("1.0.5"), Some(true));
    assert_eq!(tilde_pre.matches("1.1.0"), Some(false));

    let tilde_zero = parse_fabric_range("~0.0.0");
    assert_eq!(tilde_zero.matches("0.0.5"), Some(true));
    assert_eq!(tilde_zero.matches("0.1.0"), Some(false));

    let caret_zero_pair = parse_fabric_range("^0.0");
    assert_eq!(caret_zero_pair.matches("0.0.5"), Some(true));
    assert_eq!(caret_zero_pair.matches("0.1.0"), Some(false));

    let caret_zero_triple = parse_fabric_range("^0.0.0");
    assert_eq!(caret_zero_triple.matches("0.0.0"), Some(true));
    assert_eq!(caret_zero_triple.matches("0.0.1"), Some(false));

    let caret_zero = parse_fabric_range("^0");
    assert_eq!(caret_zero.matches("0.9.0"), Some(true));
    assert_eq!(caret_zero.matches("1.0.0"), Some(false));

    // Overflowing numeric components must not panic or wrap around.
    let huge_caret = parse_fabric_range("^18446744073709551615");
    assert_eq!(huge_caret.matches("1.0.0"), Some(false));
    let huge_tilde = parse_fabric_range("~99999999999999999999999");
    assert_eq!(huge_tilde.matches("1.0.0"), None);

    assert_eq!(parse_fabric_range("==1.0").matches("1.0"), None);
}
