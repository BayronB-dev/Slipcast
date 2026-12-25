//! Versiones: tres números y nada más, como `0.10.0`.

pub(crate) fn numbers(version: &str) -> Option<[u32; 3]> {
    let number = |part: &str| part.parse().ok().filter(|_| part.bytes().all(|b| b.is_ascii_digit()));
    let parts: Vec<u32> = version.split('.').map(number).collect::<Option<_>>()?;
    parts.try_into().ok()
}

/// 0.10.0 es más nueva que 0.9.0, aunque alfabéticamente vaya antes. Lo que no es una versión es más viejo que
/// cualquiera.
pub fn is_newer(version: &str, than: &str) -> bool {
    numbers(version) > numbers(than)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn se_comparan_por_sus_numeros() {
        assert!(is_newer("0.10.0", "0.9.9") && is_newer("1.0.0", "0.99.0") && is_newer("0.4.0", "?"));
        assert!(!is_newer("0.4.0", "0.4.0") && !is_newer("0.3.9", "0.4.0"));
        for wrong in ["", "0.4", "0.4.0.1", "0.4.x", "0.4.+1", "0.4.0 ", "-1.0.0", "0.4.99999999999"] {
            assert_eq!(numbers(wrong), None, "{wrong}");
        }
    }
}
