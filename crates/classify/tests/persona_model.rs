//! The persona weeks with the real model (I5): ignored, as it needs the sidecar built
//! (`scripts/build-model-sidecar.sh`) and the model downloaded. Run with the sidecar and model
//! named in the environment:
//!
//!     KUDU_MODEL_BIN=target/model/release/<sidecar> KUDU_MODEL=<model.gguf> \
//!         cargo test --release -p kudu-classify --test persona_model -- --ignored --nocapture

use kudu_classify::model::{self, Sidecar};
use kudu_classify::persona;
use kudu_fixtures::PersonaId;
use std::path::PathBuf;

#[test]
#[ignore = "needs the model sidecar and the model file"]
fn persona_weeks_with_the_model() {
    let bin = model::sidecar_path().expect("the sidecar (see this file's doc)");
    let file = model::model_path(&model::MODEL).expect("the model file (see this file's doc)");
    let file = PathBuf::from(file);
    for p in PersonaId::ALL {
        let dir = tempfile::tempdir().unwrap();
        let mut run = persona::record(p, &dir.path().join("p.db")).unwrap();
        let start = || Sidecar::start(model::sidecar_command(&bin, &file));
        let out = persona::evaluate(&mut run, Some(&start)).unwrap();
        eprintln!("== {}", p.slug());
        if let Some(j) = &out.job {
            let s = j.sidecar.as_ref().unwrap();
            eprintln!(
                "  model: {} asked, {} answered, prefix {} tokens, {:.1} s ({:.2} s an item), peak {} MB, cpu {:.1} s",
                j.asked,
                j.answered,
                j.prefix_tokens,
                s.wall_ms as f64 / 1000.0,
                j.ask_ms as f64 / 1000.0 / j.asked.max(1) as f64,
                s.peak_rss_bytes.unwrap_or(0) / 1_000_000,
                s.cpu_ms.unwrap_or(0) as f64 / 1000.0
            );
        }
        eprintln!("{}", out.report);
        // The target set from I5's baseline (91.7%, 90.7%, 97.1%): at least 88% everywhere.
        assert!(out.report.context.all.accuracy() >= 0.98, "{}", p.slug());
        assert!(out.report.activity.all.accuracy() >= 0.88, "{}", p.slug());
        let s = out.job.as_ref().unwrap().sidecar.as_ref().unwrap();
        assert!(
            s.wall_ms < 120_000,
            "a week's open items in under two minutes"
        );
    }
}
