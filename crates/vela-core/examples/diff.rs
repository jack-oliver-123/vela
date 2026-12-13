fn main() -> anyhow::Result<()> {
    let home = std::env::args().nth(1).expect("home");
    let core = vela_core::Core::open(home.into())?;
    for task in core.tasks()? {
        println!("{} {} {:?} {:?}", task.id, task.state, task.path, task.base);
        let diff = core.diff(&task.id)?;
        println!("diff bytes={} lines={}", diff.len(), diff.lines().count());
        println!("{diff}");
    }
    Ok(())
}
