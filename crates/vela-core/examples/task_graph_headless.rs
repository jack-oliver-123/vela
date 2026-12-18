// Browser acceptance adapter: exercise the real planner or offline recovery without Tauri.
use serde_json::json;
use std::io::{self, Read};
use vela_core::scheduler_rehearsal::preview_scheduler_recovery;
use vela_core::task_graph::{preview_task_graph, TaskGraphNode};

fn main() -> anyhow::Result<()> {
    let mut input = Vec::new();
    const MAX_INPUT: u64 = 1024 * 1024;
    io::stdin().take(MAX_INPUT + 1).read_to_end(&mut input)?;
    anyhow::ensure!(input.len() as u64 <= MAX_INPUT, "fixture input too large");
    let nodes: Vec<TaskGraphNode> = serde_json::from_slice(&input)?;
    let output = match std::env::args().nth(1).as_deref() {
        None => preview_task_graph(&nodes).and_then(|preview| Ok(serde_json::to_value(preview)?)),
        Some("scheduler-recovery") => {
            preview_scheduler_recovery(nodes).and_then(|preview| Ok(serde_json::to_value(preview)?))
        }
        Some(other) => anyhow::bail!("unknown fixture operation: {other}"),
    };
    let output = match output {
        Ok(preview) => json!({ "preview": preview }),
        Err(error) => json!({ "error": error.to_string() }),
    };
    println!("{}", serde_json::to_string(&output)?);
    Ok(())
}
