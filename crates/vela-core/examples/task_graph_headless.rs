// Browser acceptance adapter: call the real planner without loading Tauri or any workspace.
use serde_json::json;
use std::io::{self, Read};
use vela_core::task_graph::{preview_task_graph, TaskGraphNode};

fn main() -> anyhow::Result<()> {
    let mut input = Vec::new();
    const MAX_INPUT: u64 = 1024 * 1024;
    io::stdin().take(MAX_INPUT + 1).read_to_end(&mut input)?;
    anyhow::ensure!(input.len() as u64 <= MAX_INPUT, "fixture input too large");
    let nodes: Vec<TaskGraphNode> = serde_json::from_slice(&input)?;
    let output = match preview_task_graph(&nodes) {
        Ok(preview) => json!({ "preview": preview }),
        Err(error) => json!({ "error": error.to_string() }),
    };
    println!("{}", serde_json::to_string(&output)?);
    Ok(())
}
