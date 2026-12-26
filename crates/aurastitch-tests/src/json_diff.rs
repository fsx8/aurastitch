//! Compares generated JSON fixtures with the committed ones (shared by the
//! `pe_*_fixtures` bins).

use serde_json::Value;

/// First difference between two documents. Numbers may differ by 1e-9
/// (relative above 1): the last bits depend on the platform's maths library.
pub fn difference(a: &Value, b: &Value, at: &str) -> Option<String> {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            let (x, y) = (x.as_f64()?, y.as_f64()?);
            let tolerance = 1e-9 * x.abs().max(1.0);
            ((x - y).abs() > tolerance).then(|| format!("{at}: {x} != {y}"))
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => x
            .iter()
            .zip(y)
            .enumerate()
            .find_map(|(i, (x, y))| difference(x, y, &format!("{at}[{i}]"))),
        (Value::Object(x), Value::Object(y)) if x.keys().eq(y.keys()) => x
            .iter()
            .find_map(|(key, x)| difference(x, &y[key], &format!("{at}.{key}"))),
        _ => (a != b).then(|| format!("{at} differs")),
    }
}

#[test]
fn only_rounding_passes() {
    let doc = |x: f64| serde_json::json!({ "pose": [x, "a"] });
    assert_eq!(difference(&doc(0.5), &doc(0.5 + 1e-15), "$"), None);
    assert!(difference(&doc(0.5), &doc(0.5 + 1e-6), "$").is_some());
    let other = serde_json::json!({ "pose": [0.5, "b"] });
    assert!(difference(&doc(0.5), &other, "$").is_some());
}
