//! Validación del formulario de código y nombre completo (F-001, C2).

const MAX_CODE: usize = 40;
const MAX_NAME: usize = 120;

/// Datos de un participante ya validados y normalizados.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Participant {
    pub code: String,
    pub full_name: String,
}

/// Motivo de rechazo; su texto es el que ve el alumno en el formulario.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RegistrationError {
    #[error("El código es obligatorio")]
    EmptyCode,
    #[error("Escriba nombres y apellidos")]
    IncompleteName,
    #[error("El código o el nombre son demasiado largos")]
    TooLong,
    #[error("El código o el nombre contienen caracteres no permitidos")]
    InvalidCharacters,
}

/// Recorta y colapsa espacios, y valida el resultado.
pub fn validate(code: &str, full_name: &str) -> Result<Participant, RegistrationError> {
    let code = code.trim();
    let full_name = full_name.split_whitespace().collect::<Vec<_>>().join(" ");
    if code.is_empty() {
        return Err(RegistrationError::EmptyCode);
    }
    if code.chars().count() > MAX_CODE || full_name.chars().count() > MAX_NAME {
        return Err(RegistrationError::TooLong);
    }
    if code.chars().chain(full_name.chars()).any(char::is_control) {
        return Err(RegistrationError::InvalidCharacters);
    }
    let words = full_name
        .split(' ')
        .filter(|w| w.chars().any(char::is_alphabetic))
        .count();
    if words < 2 {
        return Err(RegistrationError::IncompleteName);
    }
    Ok(Participant {
        code: code.to_owned(),
        full_name,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_spaces() {
        let p = validate("  A-1 ", "  María   José  Pérez ").unwrap();
        assert_eq!(p.code, "A-1");
        assert_eq!(p.full_name, "María José Pérez");
    }

    #[test]
    fn rejects_bad_input() {
        let check = |code, name, error| assert_eq!(validate(code, name), Err(error));
        check("  ", "Ana Ruiz", RegistrationError::EmptyCode);
        check("1", "Ana", RegistrationError::IncompleteName);
        check("1", "Ana 123", RegistrationError::IncompleteName);
        let long = "x".repeat(41);
        check(&long, "Ana Ruiz", RegistrationError::TooLong);
        check("1\u{7}", "Ana Ruiz", RegistrationError::InvalidCharacters);
    }
}
