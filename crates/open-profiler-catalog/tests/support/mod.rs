use opensoft_open_profiler_catalog::{Catalog, Error, Grants, Principal, Source};
use serde_json::{json, Value};

pub const HIDDEN: &str = "RESTRICTED-SENTINEL";
pub const KEY: [u8; 32] = [37; 32];
pub fn source(company: &str) -> Source {
    Source {
        company: company.into(),
        repository: format!("{company}/profiles"),
        issuer: "https://issuer.example.invalid".into(),
        broker_ref: format!("{company}-broker"),
        required_team: Some(72),
    }
}
pub fn actor() -> Principal {
    Principal {
        issuer: "https://issuer.example.invalid".into(),
        subject: "subject-1".into(),
        client_id: "desktop".into(),
        github_id: 314,
    }
}
pub fn grant(company: &str) -> Grants {
    grant_for(company, &document(company))
}
pub fn grant_for(company: &str, data: &Value) -> Grants {
    use sha2::{Digest, Sha256};
    Grants {
        company: company.into(),
        principal: actor(),
        catalog_digest: Sha256::digest(serde_json::to_vec(data).unwrap()).into(),
        generation: 11,
        expires_at: 200,
        teams: [72].into(),
        profile_ids: ["alpha".into(), "omega".into()].into(),
    }
}
pub fn document(company: &str) -> Value {
    let profile = |id: &str, alias: &str, provider: &str| {
        json!({
        "profile_id":id,"provider":provider,"account_ref":format!("account-{id}"),
        "name":id,"aliases":[alias],"display_name":format!("{id} profile"),"expected_identity":format!("id-{id}"),
        "destination":format!("managed/{id}"),"binding_ref":format!("binding-{id}")
        })
    };
    json!({"version":1,"company":company,"profiles":[profile("omega","secondary","codex"),
 profile("hidden",HIDDEN,"claude"),profile("alpha","primary","claude")]})
}
pub fn load(company: &str, data: &Value) -> Result<Catalog, Error> {
    let bytes = serde_json::to_vec(data).unwrap();
    Catalog::read(source(company), KEY, |s| {
        assert_eq!(s.repository, format!("{company}/profiles"));
        Ok(bytes)
    })
}
pub fn catalog(company: &str) -> Catalog {
    load(company, &document(company)).unwrap()
}
