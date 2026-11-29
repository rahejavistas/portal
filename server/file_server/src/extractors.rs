use crate::state::AppState;
use axum::{
    async_trait,
    extract::{FromRef, FromRequestParts},
    http::{request::Parts, StatusCode},
};
use jsonwebtoken::{decode, encode, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

pub struct SessionUser(pub authentication::User);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claims {
    pub sub: String, // user_id
    pub email: String,
    pub wing: String,
    pub flat_number: String,
    pub designations: Vec<String>,
    /// Tokens issued before `session_version` existed have none, which is version 0.
    #[serde(default)]
    pub sv: i32,
    pub exp: usize, // expiration timestamp
}

/// Helper to generate a stateless JWT token using the configured secret.
pub fn generate_token(
    user: &authentication::User,
    secret: &str,
    expiry: std::time::Duration,
) -> Result<String, jsonwebtoken::errors::Error> {
    let expiration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as usize
        + (expiry.as_secs() as usize);

    let claims = Claims {
        sub: user.user_id.to_string(),
        email: user.email.clone(),
        wing: user.wing.clone(),
        flat_number: user.flat_number.clone(),
        designations: user.designations.clone(),
        sv: user.session_version,
        exp: expiration,
    };

    encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(secret.as_bytes()),
    )
}

#[async_trait]
impl<S> FromRequestParts<S> for SessionUser
where
    AppState: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = StatusCode;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        if let Some(user) = parts.extensions.get::<authentication::User>() {
            return Ok(SessionUser(user.clone()));
        }

        let app_state = AppState::from_ref(state);

        let (user_id, token_session_version) =
            if let Some(claims) = parts.extensions.get::<Claims>() {
                (claims.sub.parse::<i32>().unwrap_or(0), claims.sv)
            } else {
                let auth_header = parts
                    .headers
                    .get("authorization")
                    .or_else(|| parts.headers.get("Authorization"))
                    .and_then(|h| h.to_str().ok())
                    .and_then(|s| s.strip_prefix("Bearer "));

                let token = match auth_header {
                    Some(t) => t,
                    None => return Err(StatusCode::UNAUTHORIZED),
                };

                // Cryptographically decode and validate the JWT token using AppState secret
                match decode::<Claims>(
                    token,
                    &DecodingKey::from_secret(app_state.jwt_secret.as_bytes()),
                    &Validation::default(),
                ) {
                    Ok(data) => (data.claims.sub.parse::<i32>().unwrap_or(0), data.claims.sv),
                    Err(_) => return Err(StatusCode::UNAUTHORIZED),
                }
            };

        let user = match app_state.permissions_manager.get_user_by_id(user_id).await {
            Ok(Some(u)) if !u.is_orphaned() && u.session_version == token_session_version => u,
            _ => return Err(StatusCode::UNAUTHORIZED),
        };

        parts.extensions.insert(user.clone());
        Ok(SessionUser(user))
    }
}

#[cfg(test)]
mod tests {
    use super::Claims;

    #[test]
    fn a_token_without_a_session_version_counts_as_version_zero() {
        let claims: Claims = serde_json::from_str(
            r#"{"sub":"1","email":"a@b.c","wing":"A","flat_number":"1","designations":[],"exp":1}"#,
        )
        .unwrap();
        assert_eq!(claims.sv, 0);
    }
}
