//! Whether Kontor governs the work of this process, so that its refusals are final.
//!
//! `<PROJECT KEY>_ORCHESTRATION_SURFACE` decides when it is set. Otherwise
//! Kontor governs only inside a seat it started, which carries `KONTOR_AUTH`.

/// The environment variable that names the surface for one project.
pub(crate) fn surface_variable(project_key: &str) -> String {
    format!("{}_ORCHESTRATION_SURFACE", project_key.to_ascii_uppercase())
}

/// Whether Kontor governs this work. An unknown surface is an error: a typing
/// mistake must not switch the rule off.
pub(crate) fn kontor_governs(project_key: &str) -> Result<bool, String> {
    governs(project_key, |name| {
        std::env::var_os(name).map(|value| value.to_string_lossy().into_owned())
    })
}

fn governs(project_key: &str, read: impl Fn(&str) -> Option<String>) -> Result<bool, String> {
    let name = surface_variable(project_key);
    let surface = read(&name).unwrap_or_default().trim().to_ascii_lowercase();
    match surface.as_str() {
        "" => Ok(read("KONTOR_AUTH").is_some_and(|value| !value.is_empty())),
        "kontor" | "kontor-governed" => Ok(true),
        "paseo" | "paseo-direct" => Ok(false),
        other => Err(format!("{name}={other}; expected paseo or kontor")),
    }
}

#[cfg(test)]
mod tests {
    use super::governs;

    #[test]
    fn the_variable_decides_before_the_seat_and_a_typing_mistake_is_refused() {
        let cases = [
            (None, None, Ok(false)),
            (None, Some("token"), Ok(true)),
            (None, Some(""), Ok(false)),
            (Some("  "), Some("token"), Ok(true)),
            (Some("paseo"), Some("token"), Ok(false)),
            (Some("paseo-direct"), Some("token"), Ok(false)),
            (Some(" Kontor "), None, Ok(true)),
            (Some("kontor-governed"), None, Ok(true)),
            (
                Some("kontr"),
                Some("token"),
                Err("EXM_ORCHESTRATION_SURFACE=kontr; expected paseo or kontor".to_owned()),
            ),
        ];
        for (surface, seat, expected) in cases {
            let answer = governs("exm", |name| match name {
                "EXM_ORCHESTRATION_SURFACE" => surface.map(str::to_owned),
                "KONTOR_AUTH" => seat.map(str::to_owned),
                other => panic!("unexpected variable {other}"),
            });
            assert_eq!(answer, expected, "{surface:?} {seat:?}");
        }
    }
}
