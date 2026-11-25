//! Pure field validation and the email mask (booplet-8zm).

use super::*;

pub(super) fn validate_fields(fields: &[Field]) -> Result<(), (String, &'static str)> {
    for field in fields {
        if let Err(issue) = crate::wizard_fields::validate(&field.spec, field.value()) {
            return Err((issue, field.spec.id));
        }
    }
    Ok(())
}

/// `j•••@example.com`: the sign-in code screen names the inbox without putting
/// the whole address on screen.
pub(super) fn mask_email(email: &str) -> String {
    let Some((local, domain)) = email.split_once('@') else {
        return email.to_string();
    };
    let first = local.chars().next().unwrap_or('•');
    format!("{first}•••@{domain}")
}
