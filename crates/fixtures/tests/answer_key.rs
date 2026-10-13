//! Committed answer keys: `crates/fixtures/keys/<slug>.json` must match the key generated for
//! `DEFAULT_SEED`. Set `SOLO_REGEN_KEYS=1` to rewrite them instead of comparing.

use solo_fixtures::{week, PersonaId, DEFAULT_SEED};

fn key_path(slug: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("keys")
        .join(format!("{slug}.json"))
}

#[test]
fn committed_keys_match() {
    let regen = std::env::var("SOLO_REGEN_KEYS")
        .map(|v| v == "1")
        .unwrap_or(false);
    for persona in PersonaId::ALL {
        let w = week(persona, DEFAULT_SEED);
        let json = serde_json::to_string_pretty(&w.key).unwrap();
        let path = key_path(persona.slug());
        if regen {
            std::fs::write(&path, format!("{json}\n")).unwrap();
            continue;
        }
        let committed = std::fs::read_to_string(&path).unwrap_or_else(|e| {
            panic!(
                "missing committed key {path:?}: {e}. Run with SOLO_REGEN_KEYS=1 to generate it."
            )
        });
        let committed_key: solo_fixtures::AnswerKey = serde_json::from_str(&committed).unwrap();
        assert_eq!(
            committed_key,
            w.key,
            "answer key for {} drifted from {path:?}",
            persona.slug()
        );
    }
}
