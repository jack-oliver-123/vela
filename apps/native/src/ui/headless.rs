use super::{Core, Screen, VelaApp};
use gpui_kit::{
    base::{test_support::texts, Root},
    point, px, size,
    test::TestWindowExt,
    AppContext, Bounds, Pixels, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext,
    Window,
};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::time::Instant;

struct Fixture {
    db: Connection,
    home: tempfile::TempDir,
}

impl Fixture {
    fn new(cx: &mut TestAppContext) -> Self {
        cx.update(gpui_kit::init);
        let home = tempfile::tempdir().unwrap();
        drop(Core::open(home.path().to_owned()).unwrap());
        let db = Connection::open(home.path().join("native.db")).unwrap();
        db.execute(
            "INSERT INTO repositories(id,name,root_path,env_kind,created_at) VALUES('repo','demo',?1,'windows',0)",
            [home.path().to_str().unwrap()],
        ).unwrap();
        db.execute_batch(
            "INSERT INTO tasks(id,repo_id,mode,exec_mode,sandbox_tier,engine_id,title,state,worktree_path,branch_name,base_ref,owns_worktree,slot,created_at,updated_at)
             SELECT 'task',id,'vela','local','readOnly','mock','证据台','READY_FOR_REVIEW',root_path,'main','main',0,1,0,0 FROM repositories;
             INSERT INTO sessions(id,task_id,engine_id,created_at) VALUES('session','task','mock',0);",
        ).unwrap();
        Self { db, home }
    }

    fn step(&self, run: &str, index: u64, name: &str, fields: Value) {
        let mut data = json!({
            "runId":run, "stepIndex":index, "stepName":name, "tier":"fast",
            "status":"passed", "durationMs":0, "exitCode":0, "artifactPaths":[]
        });
        data.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        self.db.execute(
            "INSERT INTO events(task_id,session_id,kind,payload_json,created_at) VALUES('task','session','verify.result',?1,0)",
            [data.to_string()],
        ).unwrap();
    }

    fn file(&self, name: &str, contents: &str) {
        let directory = self.home.path().join("evidence/task/latest/0");
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join(name), contents).unwrap();
    }

    fn open(&self, cx: &mut TestAppContext) -> VisualTestContext {
        self.open_entity(cx).1
    }

    fn open_entity(
        &self,
        cx: &mut TestAppContext,
    ) -> (gpui_kit::Entity<VelaApp>, VisualTestContext) {
        self.open_screen(cx, Screen::Focus, 1)
    }

    fn open_screen(
        &self,
        cx: &mut TestAppContext,
        screen: Screen,
        right_tab: usize,
    ) -> (gpui_kit::Entity<VelaApp>, VisualTestContext) {
        let core = Core::open(self.home.path().to_owned()).unwrap();
        let mut view = None;
        let handle = cx.open_window(size(px(1356.), px(960.)), |window, cx| {
            let entity = cx.new(|cx| {
                let mut app = VelaApp::new(core, window, cx);
                app.selected_task = Some("task".into());
                app.screen = screen;
                app.right_tab = right_tab;
                app.sync().unwrap();
                app
            });
            view = Some(entity.clone());
            Root::new(entity, window, cx)
        });
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        visual.run_until_parked();
        visual.update(|window, cx| window.render_frame(cx));
        (view.unwrap(), visual)
    }

    fn event(&self, kind: &str, data: Value) {
        self.db
            .execute(
                "INSERT INTO events(task_id,session_id,kind,payload_json,created_at) VALUES('task','session',?1,?2,0)",
                [kind, &data.to_string()],
            )
            .unwrap();
    }
}

fn visible(window: &Window, label: &str) -> Bounds<Pixels> {
    let painted = texts(window);
    painted
        .iter()
        .find(|item| item.visible() && item.text() == label)
        .unwrap_or_else(|| {
            panic!(
                "未显示 {label}：{:?}",
                painted
                    .iter()
                    .filter(|item| item.visible())
                    .map(|item| item.text())
                    .take(30)
                    .collect::<Vec<_>>()
            )
        })
        .bounds()
}

#[gpui_kit::test]
fn steps_align_at_all_display_scales(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    fixture.step("latest", 1, "单元测试", json!({"durationMs":11800}));
    fixture.step("latest", 0, "类型检查", json!({"durationMs":2400}));
    let mut visual = fixture.open(cx);
    for scale in [1., 1.25, 1.5, 2.] {
        visual.simulate_scale_factor_change(scale);
        visual.update(|window, cx| {
            window.render_frame(cx);
            assert_eq!(window.scale_factor(), scale);
            visible(window, "全部验收通过");
            visible(window, "耗时 14.2s");
            assert!(window.find("verify-rerun").visible());
            let first = visible(window, "类型检查");
            let subtitle = visible(window, "已通过 · 退出码 0 · 步骤 1");
            let second = visible(window, "单元测试");
            assert!(first.bottom() <= subtitle.top() && subtitle.bottom() < second.top());
            assert!(first.size.height > subtitle.size.height);
            let short = visible(window, "2.4s");
            let long = visible(window, "11.8s");
            assert!((short.right() - long.right()).abs() <= px(1.));
            assert!(short.left() > window.bounds().size.width / 2.);
            assert!(long.left() > window.bounds().size.width / 2.);
        });
    }
}

#[gpui_kit::test]
fn empty_step_and_missing_semantic_counts(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    fixture.file("result.log", "test");
    fixture.step(
        "latest",
        0,
        "无摘要",
        json!({"artifactPaths":["result.log"]}),
    );
    fixture.step("latest", 1, "空步骤", json!({}));
    fixture.open(cx).update(|window, _| {
        visible(window, "日志 1");
        visible(window, "证据产物 (0)");
        visible(window, "暂无附加证据");
        visible(window, "Console 报错 未采集");
        visible(window, "网络 404 未采集");
        assert!(!texts(window)
            .iter()
            .any(|item| item.text().contains("索引读取失败")));
    });
}

#[gpui_kit::test]
fn skipped_and_optional_failure_keep_step_details(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    fixture.step("latest", 0, "前置", json!({"hook":true}));
    fixture.step(
        "latest",
        1,
        "路径未命中",
        json!({"status":"skipped","exitCode":null}),
    );
    fixture.step(
        "latest",
        2,
        "巡检",
        json!({"optional":true,"status":"failed","exitCode":1}),
    );
    fixture.open(cx).update(|window, _| {
        visible(window, "全部通过（含 1 项跳过）");
        visible(window, "已通过 · 退出码 0 · 钩子 · 步骤 1");
        visible(window, "已跳过 · 步骤 2");
        visible(window, "失败 · 退出码 1 · 可选 · 步骤 3");
    });
}

#[gpui_kit::test]
fn reads_only_after_selection(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    fixture.file("report.md", "# 已选报告");
    fixture.file("other.log", "never read");
    fixture.step(
        "latest",
        0,
        "按需读取",
        json!({"artifactPaths":["report.md","other.log"]}),
    );
    let lock = |name: &str| {
        let path = fixture
            .home
            .path()
            .join("evidence/task/latest/0")
            .join(name);
        let file = fs::File::options()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        assert_eq!(fs::File::open(&path).unwrap_err().raw_os_error(), Some(32));
        file
    };
    let report = lock("report.md");
    let _other = lock("other.log");
    let mut visual = fixture.open(cx);
    visual.update(|window, cx| {
        visible(window, "证据产物 (2)");
        assert!(window.find("evidence-latest-0-report.md").visible());
        assert!(window.try_find("evidence-markdown-scroll").is_none());
        println!("列表：两个文件均禁止读内容，元数据可见");
        window.click("evidence-latest-0-report.md", cx);
        assert!(window.try_find("evidence-markdown-scroll").is_none());
        assert!(texts(window)
            .iter()
            .any(|item| item.visible() && item.text().contains("os error 32")));
        drop(report);
        window.click("evidence-latest-0-report.md", cx);
    });
    visual.run_until_parked();
    visual.update(|window, cx| {
        window.render_frame(cx);
        visible(window, "已选报告");
        println!("选中：共享冲突 32；仅解除 report.md 的锁后，报告正文可见");
    });
}

#[gpui_kit::test]
fn rejects_escape_and_stale_registration_visibly(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    fixture.file("private.md", "# 不可见正文");
    fixture.step(
        "latest",
        0,
        "过期登记",
        json!({"artifactPaths":["private.md"]}),
    );
    fixture.step(
        "latest",
        1,
        "越界",
        json!({"artifactPaths":["../escape.log"]}),
    );
    fixture.open(cx).update(|window, cx| {
        visible(window, "证据索引读取失败：路径越界或受保护：evidence/task/latest/1/../escape.log");
        fixture.db.execute("UPDATE events SET payload_json=json_set(payload_json,'$.artifactPaths',json('[]')) WHERE json_extract(payload_json,'$.stepIndex')=0", []).unwrap();
        window.click("evidence-latest-0-private.md", cx);
        visible(window, "无此任务证据");
        assert!(window.try_find("evidence-markdown-scroll").is_none());
    });
}

#[gpui_kit::test]
fn markdown_table_scrolls_inside_780px(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let report = format!("# 测试报告\n\n- 验收结果\n\n| 首列 | 路径 | 末列 |\n| --- | --- | --- |\n| 类型 | {} | 通过 |\n\n```rust\nfn preview() {{}}\n```\n\n[外链](https://example.com)", "long/path/".repeat(30));
    fixture.file("wide.md", &report);
    fixture.step("latest", 0, "宽表", json!({"artifactPaths":["wide.md"]}));
    let mut visual = fixture.open(cx);
    visual.update(|window, cx| window.click("evidence-latest-0-wide.md", cx));
    visual.run_until_parked();
    let first = visual.update(|window, cx| {
        window.render_frame(cx);
        let preview = window.find("evidence-markdown-scroll").bounds();
        assert_eq!(preview.size.width - px(16.), px(780.));
        assert!(preview.size.height >= px(200.));
        visible(window, "测试报告");
        visible(window, "验收结果");
        assert!(texts(window)
            .iter()
            .any(|item| item.visible() && item.text().contains("preview")));
        assert!(texts(window)
            .iter()
            .any(|item| item.visible() && item.text() == "外链"));
        assert!(!texts(window)
            .iter()
            .any(|item| item.visible() && item.text() == "末列"));
        visible(window, "首列")
    });
    visual.simulate_mouse_move(first.center(), None, Default::default());
    visual.simulate_event(ScrollEvent {
        position: first.center(),
        delta: ScrollDelta::Pixels(point(px(-5000.), px(0.))),
        ..Default::default()
    });
    visual.update(|window, cx| {
        window.render_frame(cx);
        let last = visible(window, "末列");
        assert_eq!(last.top(), first.top());
        assert!(last.right() <= window.find("evidence-markdown-scroll").bounds().right());
        visible(window, "测试报告");
        window.click("close-evidence", cx);
        assert!(window.try_find("evidence-markdown-scroll").is_none());
    });
}

fn png_1x1() -> Vec<u8> {
    use std::io::Write;
    let mut zlib = Vec::new();
    let mut encoder = flate2::write::ZlibEncoder::new(&mut zlib, flate2::Compression::fast());
    encoder.write_all(&[0, 255, 255, 255]).unwrap();
    encoder.finish().unwrap();
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |tag: &[u8; 4], data: &[u8]| {
        png.extend((data.len() as u32).to_be_bytes());
        png.extend(tag);
        png.extend(data);
        let mut crc = 0xffff_ffffu32;
        for byte in tag.iter().chain(data) {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 == 0 {
                    crc >> 1
                } else {
                    0xedb8_8320 ^ (crc >> 1)
                };
            }
        }
        png.extend((!crc).to_be_bytes());
    };
    chunk(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0]);
    chunk(b"IDAT", &zlib);
    chunk(b"IEND", &[]);
    png
}

#[gpui_kit::test]
fn gallery_cards_preview_keyboard_and_filter(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let dir = fixture.home.path().join("evidence/task/latest/0");
    fs::create_dir_all(&dir).unwrap();
    let mut paths = vec![];
    for index in 1..=8 {
        let name = format!("shot-{index}.png");
        fs::write(dir.join(&name), png_1x1()).unwrap();
        paths.push(name);
    }
    fixture.file("report.md", "# 报告");
    paths.push("report.md".into());
    fixture.step("latest", 0, "截图与报告", json!({"artifactPaths":paths}));
    let (app, mut visual) = fixture.open_entity(cx);
    visual.update(|window, cx| {
        visible(window, "证据产物 (9)");
        assert!(window.find("evidence-card-latest-0-0").visible());
        let a = window.find("evidence-card-latest-0-0").bounds();
        let b = window.find("evidence-card-latest-0-1").bounds();
        assert!((a.top() - b.top()).abs() < px(1.));
        assert!(a.right() <= b.left());
        assert_eq!(
            window.find("evidence-card-latest-0-0").label(),
            Some("shot-1.png")
        );
        assert!(window.find("evidence-latest-0-report.md").visible());
        assert!(texts(window)
            .iter()
            .any(|item| item.text().contains("点击加载截图")));
        assert!(window.try_find("evidence-picture").is_none());
        window.click("evidence-card-latest-0-0", cx);
        assert!(window.find("evidence-picture").visible());
        app.read_with(cx, |app, _| {
            assert!(matches!(
                app.draft.evidence,
                Some(super::Preview::Picture(_))
            ));
            assert_eq!(
                app.evidence_pick.as_ref().map(|(_, _, index)| *index),
                Some(0)
            );
        });
        window.activate_window();
    });
    visual.run_until_parked();
    visual.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.is_window_active());
        window.press("down", cx);
        assert!(window.find("evidence-picture").visible());
        app.read_with(cx, |app, _| {
            assert_eq!(
                app.evidence_pick.as_ref().map(|(_, _, index)| *index),
                Some(1)
            );
        });
        window.click("evidence-filter", cx);
        window.input("zzz", cx);
        assert!(texts(window)
            .iter()
            .any(|item| item.visible() && item.text().contains("没有匹配的证据")));
        assert!(window.try_find("evidence-card-latest-0-0").is_none());
    });
}

#[gpui_kit::test]
fn run_picker_defaults_to_latest_and_switches(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    fixture.step(
        "old-run",
        0,
        "旧前置",
        json!({"status":"skipped","exitCode":null}),
    );
    fixture.step(
        "old-run",
        1,
        "旧可选",
        json!({"optional":true,"status":"failed","exitCode":1}),
    );
    fixture.step("new-run", 0, "新验收", json!({}));
    let mut visual = fixture.open(cx);
    visual.update(|window, cx| {
        visible(window, "全部验收通过");
        visible(window, "新验收");
        assert!(window.try_find("run-old-run").is_none());
        window.click("run-picker", cx);
        assert!(window.find("run-old-run").visible());
        window.click("run-old-run", cx);
        visible(window, "全部通过（含 1 项跳过）");
        visible(window, "已跳过 · 步骤 1");
        visible(window, "失败 · 退出码 1 · 可选 · 步骤 2");
    });
}

#[gpui_kit::test]
fn keyboard_switches_the_clicked_step_gallery(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    for (step, prefix) in [(0u64, "a"), (1u64, "b")] {
        let dir = fixture
            .home
            .path()
            .join(format!("evidence/task/latest/{step}"));
        fs::create_dir_all(&dir).unwrap();
        for index in 1..=2 {
            fs::write(dir.join(format!("{prefix}-{index}.png")), png_1x1()).unwrap();
        }
    }
    fixture.step(
        "latest",
        0,
        "第一组",
        json!({"artifactPaths":["a-1.png","a-2.png"]}),
    );
    fixture.step(
        "latest",
        1,
        "第二组",
        json!({"artifactPaths":["b-1.png","b-2.png"]}),
    );
    let (app, mut visual) = fixture.open_entity(cx);
    visual.update(|window, cx| {
        window.click("evidence-card-latest-0-0", cx);
        window.activate_window();
    });
    visual.run_until_parked();
    visual.update(|window, cx| {
        window.render_frame(cx);
        window.press("down", cx);
        app.read_with(cx, |app, _| {
            assert_eq!(app.evidence_pick, Some(("latest".to_owned(), 0, 1)));
        });
        window.click("close-evidence", cx);
        window.click("evidence-card-latest-1-0", cx);
        window.activate_window();
    });
    visual.run_until_parked();
    visual.update(|window, cx| {
        window.render_frame(cx);
        window.press("down", cx);
        app.read_with(cx, |app, _| {
            assert_eq!(app.evidence_pick, Some(("latest".to_owned(), 1, 1)));
        });
    });
}

#[gpui_kit::test]
fn rerun_is_blocked_while_verification_is_running(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    fixture.step(
        "latest",
        0,
        "运行中的步骤",
        json!({"status":"running","exitCode":null}),
    );
    let mut visual = fixture.open(cx);
    visual.update(|window, cx| {
        visible(window, "运行中");
        assert_eq!(window.find("verify-rerun").disabled(), Some(true));
        window.click("verify-rerun", cx);
        assert!(window.try_find("verify-rerun").is_some());
    });
}

#[gpui_kit::test]
fn unknown_extension_falls_back_to_text_preview(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    fixture.file("notes.weird", "hello evidence");
    fixture.step(
        "latest",
        0,
        "未知类型",
        json!({"artifactPaths":["notes.weird"]}),
    );
    let mut visual = fixture.open(cx);
    visual.update(|window, cx| {
        window.click("evidence-latest-0-notes.weird", cx);
        assert!(window.find("evidence-text").visible());
        assert!(texts(window)
            .iter()
            .any(|item| item.text().contains("hello evidence")));
    });
}

#[gpui_kit::test]
fn evidence_256_items_scroll_and_time(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let dir = fixture.home.path().join("evidence/task/latest/0");
    fs::create_dir_all(&dir).unwrap();
    let mut paths = Vec::with_capacity(256);
    for index in 0..256 {
        let name = format!("item-{index:03}.png");
        fs::write(dir.join(&name), png_1x1()).unwrap();
        paths.push(name);
    }
    fixture.step("latest", 0, "压测", json!({"artifactPaths":paths}));
    let started = Instant::now();
    let mut visual = fixture.open(cx);
    let elapsed = started.elapsed();
    println!("256 项证据展开耗时 {elapsed:?}");
    assert!(
        elapsed.as_millis() < 5000,
        "256 项展开耗时过长：{elapsed:?}"
    );
    visual.update(|window, cx| {
        window.render_frame(cx);
        visible(window, "证据产物 (256)");
        let grid = window.find("evidence-cards-latest:0");
        assert!(grid.bounds().size.height <= px(361.), "{:?}", grid.bounds());
        let first = window.find("evidence-card-latest-0-0").bounds();
        window.scroll(
            "evidence-cards-latest:0",
            ScrollDelta::Pixels(point(px(0.), px(-100000.))),
            cx,
        );
        let last = window.find("evidence-card-latest-0-255").bounds();
        assert!(
            last.top() > first.top(),
            "滚动后末项应下移：{first:?} -> {last:?}"
        );
        let scroll_elapsed = Instant::now();
        for _ in 0..10 {
            window.render_frame(cx);
        }
        println!("256 项区域 10 帧重绘耗时 {:?}", scroll_elapsed.elapsed());
    });
}

#[gpui_kit::test]
fn reopening_profile_restores_evidence_panel(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    fixture.file("report.md", "# 持久化检查");
    fixture.step(
        "latest",
        0,
        "重开验收",
        json!({"artifactPaths":["report.md"]}),
    );
    let mut first = fixture.open(cx);
    first.update(|window, cx| {
        visible(window, "证据产物 (1)");
        visible(window, "全部验收通过");
        window.click("evidence-latest-0-report.md", cx);
        visible(window, "持久化检查");
    });
    first.update(|window, _| window.remove_window());
    drop(first);
    cx.run_until_parked();
    let mut reopened = fixture.open(cx);
    reopened.update(|window, _| {
        visible(window, "证据产物 (1)");
        visible(window, "全部验收通过");
    });
}

#[gpui_kit::test]
fn reopened_crashed_task_shows_single_interrupt_reason_and_exits_working(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    fixture
        .db
        .execute_batch(
            "INSERT INTO sessions(id,task_id,engine_id,created_at) VALUES('session-task','task','vela-builtin',0);
             UPDATE tasks SET state='WORKING',engine_id='vela-builtin' WHERE id='task';",
        )
        .unwrap();
    fixture.event(
        "message.delta",
        json!({"role":"user","chunk":"继续执行长任务","turnId":"turn-crash"}),
    );

    let (app, mut visual) = fixture.open_screen(cx, Screen::Vela, 0);
    visual.update(|window, cx| {
        window.render_frame(cx);
        let painted = texts(window);
        let expected = "重启恢复：上次任务已中断，未重放写入或命令。";
        let matches: Vec<_> = painted
            .iter()
            .filter(|item| item.visible() && item.text() == expected)
            .collect();
        assert_eq!(matches.len(), 1, "重启恢复原因应仅展示一次");
        assert!(
            !painted
                .iter()
                .any(|item| item.text() == "上次任务已中断，未重放写入或命令。"),
            "旧兼容系统文本不应重复渲染"
        );
        assert!(
            window.try_find("stop-turn").is_none(),
            "重开后的任务不应残留运行中的停止按钮"
        );
        app.read_with(cx, |app, _| {
            let task = app.task().expect("应加载当前任务");
            assert_eq!(task.state, "READY_FOR_REVIEW");
            assert!(!task.accepting_prompts);
            assert!(app.tasks.iter().all(|item| item.state != "WORKING"));
        });
    });
}

#[gpui_kit::test]
fn headless_projects_interrupt_and_compacted_events_without_duplicates(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    fixture.event(
        "kernel.interrupt",
        json!({"turnId":"t1","kind":"user_stop","reason":"已停止"}),
    );
    fixture.event(
        "message.delta",
        json!({"role":"system","chunk":"已停止。","turnId":"legacy-stop"}),
    );
    fixture.event(
        "kernel.interrupt",
        json!({"turnId":"t2","kind":"model_error","reason":"自研内核中断：上游超时"}),
    );
    fixture.event(
        "message.delta",
        json!({"role":"system","chunk":"自研内核中断：上游超时。","turnId":"legacy-err"}),
    );
    fixture.event(
        "kernel.compacted",
        json!({
            "turnId":"t3",
            "mode":"summary",
            "summary":"已保留核心约束",
            "removed":6,
            "preserved":3,
            "historyRetainedOnDisk":true,
            "reason":"context_watermark"
        }),
    );
    fixture.event(
        "kernel.compacted",
        json!({
            "turnId":"t4",
            "mode":"truncate",
            "summary":null,
            "removed":4,
            "preserved":3,
            "historyRetainedOnDisk":true,
            "reason":"summary_failed",
            "fallbackReason":"摘要超预算"
        }),
    );
    fixture.event(
        "kernel.compacted",
        json!({
            "turnId":"t5",
            "mode":"truncate",
            "summary":null,
            "removed":2,
            "preserved":3,
            "historyRetainedOnDisk":true,
            "reason":"manual"
        }),
    );
    fixture.event("kernel.usage", json!({"turnId":"t5","input":12}));
    fixture.event(
        "message.delta",
        json!({
            "role":"agent",
            "chunk":"compact {\"historyRetainedOnDisk\":true,\"preserved\":3,\"removedMessages\":2}",
            "turnId":"t5"
        }),
    );

    let (app, mut visual) = fixture.open_screen(cx, Screen::Vela, 0);
    visual.update(|window, cx| {
        window.render_frame(cx);
        let painted = texts(window);
        let expected_lines = [
            "已停止",
            "模型中断：自研内核中断：上游超时",
            "上下文已自动压缩（交接摘要） · 移出 6 条历史",
            "上下文已自动压缩（降级截断） · 移出 4 条历史 · 摘要超预算",
            "上下文已手动压缩（游标截断） · 移出 2 条历史",
        ];
        for expected in expected_lines {
            let count = painted
                .iter()
                .filter(|item| item.visible() && item.text() == expected)
                .count();
            assert_eq!(count, 1, "预期 {expected:?} 恰好渲染一次，实际 {count} 次");
        }
        for duplicate in [
            "已停止。",
            "自研内核中断：上游超时。",
            "compact {\"historyRetainedOnDisk\":true",
        ] {
            assert!(
                !painted.iter().any(|item| item.text().contains(duplicate)),
                "不应渲染重复兼容文本：{duplicate}"
            );
        }
        app.read_with(cx, |app, _| {
            let projected: Vec<&str> = app
                .rows()
                .iter()
                .map(|row| match &row.kind {
                    super::RowKind::System(text) => text.as_str(),
                    _ => panic!("不应产生多余的重复行"),
                })
                .collect();
            assert_eq!(projected, expected_lines);
        });
    });
}

#[gpui_kit::test]
fn chat_keeps_780px_centered_lane_and_collapsible_sidebar(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    fixture.event(
        "message.delta",
        json!({"role":"user","chunk":"检查阅读宽度与侧边栏收起","turnId":"t-lane"}),
    );
    fixture.event(
        "message.delta",
        json!({"role":"agent","chunk":"对话阅读区严格居中并限制在 780px。","turnId":"t-lane"}),
    );
    let (app, mut visual) = fixture.open_screen(cx, Screen::Vela, 0);
    visual.update(|window, cx| {
        window.render_frame(cx);
        let sidebar = window.find("sidebar-root").bounds();
        assert_eq!(sidebar.size.width, px(220.));
        let lane = window.find("chat-lane").bounds();
        assert!(lane.size.width <= px(780.5), "阅读泳道超宽：{lane:?}");
        let canvas_left = sidebar.right();
        let canvas_right = window.bounds().size.width;
        let left_margin = lane.left() - canvas_left;
        let right_margin = canvas_right - lane.right();
        assert!(
            (left_margin - right_margin).abs() <= px(2.),
            "对话泳道未居中：left={left_margin:?}, right={right_margin:?}"
        );

        window.click("toggle-sidebar-btn", cx);
        window.render_frame(cx);
        assert!(window.try_find("sidebar-root").is_none());

        window.click("toggle-sidebar-btn", cx);
        window.render_frame(cx);
        assert!(window.find("sidebar-root").visible());

        window.click("sidebar-home", cx);
        window.render_frame(cx);
        assert!(window.find("send").visible());
        app.read_with(cx, |app, _| {
            assert!(app.selected_task.is_none());
            assert!(app.screen == Screen::Vela);
        });
    });
}

#[gpui_kit::test]
fn focus_pins_composer_at_bottom_and_navigates_back_to_agents(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    for index in 0..35 {
        fixture.event(
            "message.delta",
            json!({
                "role": if index % 2 == 0 { "user" } else { "agent" },
                "chunk": format!("第 {index} 条长对话记录，用于验证 Focus 左栏底部输入框不会随消息滚出视口。"),
                "turnId": format!("turn-{index}")
            }),
        );
    }
    let (app, mut visual) = fixture.open_screen(cx, Screen::Focus, 1);
    visual.update(|window, cx| {
        window.render_frame(cx);
        let composer = window.find("focus-composer").bounds();
        let win = window.bounds().size;
        assert!(
            composer.right() <= px(441.),
            "Focus 输入区应留在左侧栏内：{composer:?}"
        );
        assert!(
            composer.bottom() <= win.height + px(1.) && composer.top() > win.height / 2.,
            "Focus 输入区应固定在左栏底部：{composer:?}, window={win:?}"
        );
        assert!(
            !texts(window).iter().any(|item| item.text() == ":0"),
            "未分配端口时不应显示 :0 占位徽章"
        );

        window.click("back-agents", cx);
        window.render_frame(cx);
        assert!(window.find("sidebar-root").visible());
        app.read_with(cx, |app, _| {
            assert!(app.screen == Screen::Agents);
        });
    });
}

#[gpui_kit::test]
fn overlay_command_palette_opens_centered_and_dismisses(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (_, mut visual) = fixture.open_screen(cx, Screen::Agents, 0);
    visual.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("overlay-card").is_none());
        window.click("commands", cx);
        window.render_frame(cx);
        let card = window.find("overlay-card").bounds();
        let win = window.bounds().size;
        let center_dx = ((card.left() + card.right()) / 2. - win.width / 2.).abs();
        assert!(center_dx <= px(2.), "弹层未水平居中：{card:?}");

        window.click("overlay-close", cx);
        window.render_frame(cx);
        assert!(window.try_find("overlay-card").is_none());
    });
}

#[gpui_kit::test]
fn tool_disclosure_row_expands_and_collapses_on_click(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    fixture.event(
        "tool.call",
        json!({"callId":"call-read-1","summaryLabel":"读取 DESIGN.md"}),
    );
    fixture.event(
        "tool.result",
        json!({"callId":"call-read-1","status":"completed","durationMs":38}),
    );

    let (app, mut visual) = fixture.open_screen(cx, Screen::Vela, 0);
    visual.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.find("tool-row-call-read-1").visible());
        assert!(window.try_find("tool-detail-panel-call-read-1").is_none());
        app.read_with(cx, |app, _| {
            assert!(!app.is_tool_expanded("call-read-1"));
        });

        window.click("tool-row-call-read-1", cx);
        window.render_frame(cx);
        assert!(
            window.find("tool-detail-panel-call-read-1").visible(),
            "点击工具折叠行后应在首帧立即可见详情"
        );
        app.read_with(cx, |app, _| {
            assert!(app.is_tool_expanded("call-read-1"));
        });

        window.click("tool-row-call-read-1", cx);
        window.render_frame(cx);
        assert!(window.try_find("tool-detail-panel-call-read-1").is_none());
        app.read_with(cx, |app, _| {
            assert!(!app.is_tool_expanded("call-read-1"));
        });
    });
}

#[gpui_kit::test]
fn segmented_control_and_focus_tabs_switch_smoothly(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (app, mut visual) = fixture.open_screen(cx, Screen::Vela, 0);
    visual.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.find("segment-Vela").visible());
        assert!(window.find("segment-Agents").visible());

        window.click("segment-Agents", cx);
        window.render_frame(cx);
        assert!(window.find("sidebar-root").visible());
        app.read_with(cx, |app, _| {
            assert!(app.screen == Screen::Agents);
            assert!(app.screen_anim_gen > 0);
        });

        window.click("segment-Vela", cx);
        window.render_frame(cx);
        app.read_with(cx, |app, _| {
            assert!(app.screen == Screen::Vela);
        });
    });

    app.update(cx, |app, cx| {
        app.screen = Screen::Focus;
        app.right_tab = 0;
        cx.notify();
    });
    visual.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.find("tab-Diff").visible());
        assert!(window.find("tab-Verify").visible());
        assert!(window.find("tab-Shell").visible());

        window.click("tab-Verify", cx);
        window.render_frame(cx);
        app.read_with(cx, |app, _| {
            assert_eq!(app.right_tab, 1);
            assert!(app.tab_anim_gen > 0);
        });

        window.click("tab-Shell", cx);
        window.render_frame(cx);
        app.read_with(cx, |app, _| {
            assert_eq!(app.right_tab, 2);
        });
    });
}

#[gpui_kit::test]
fn overlay_dismisses_via_immediate_escape_and_scrim_click(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (app, mut visual) = fixture.open_screen(cx, Screen::Agents, 0);
    visual.update(|window, cx| {
        window.activate_window();
        window.render_frame(cx);

        // 打开命令面板后无需点击内部元素，直接按 Esc 即可立即关闭
        window.click("commands", cx);
        window.render_frame(cx);
        assert!(window.find("overlay-card").visible());
        window.press("escape", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("overlay-card").is_none(),
            "打开命令面板后直接按 Esc 应立即关闭弹层"
        );
        app.read_with(cx, |app, _| assert!(!app.show_commands));

        // 再次打开后点击背景遮罩边缘（避开居中卡片）应立即关闭
        window.click("commands", cx);
        window.render_frame(cx);
        assert!(window.find("overlay-card").visible());
        window.click_at("overlay-backdrop", point(px(16.), px(16.)), cx);
        window.render_frame(cx);
        assert!(
            window.try_find("overlay-card").is_none(),
            "点击遮罩背景应关闭弹层"
        );
        app.read_with(cx, |app, _| assert!(!app.show_commands));

        // 新建任务弹层同样支持直接按 Esc 关闭
        window.click("new", cx);
        window.render_frame(cx);
        assert!(window.find("overlay-card").visible());
        window.press("escape", cx);
        window.render_frame(cx);
        assert!(window.try_find("overlay-card").is_none());
        app.read_with(cx, |app, _| assert!(!app.show_new_task));
    });
}

#[gpui_kit::test]
fn diff_review_pill_appears_and_dispatches_staged_comments(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (app, mut visual) = fixture.open_screen(cx, Screen::Focus, 1);
    app.update(cx, |app, cx| {
        app.right_tab = 0;
        app.diff_seq = 0;
        cx.notify();
    });
    visual.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("send-comments").is_none(),
            "无暂存批注时不应浮出 Diff 审查胶囊"
        );
    });

    app.update(cx, |app, cx| {
        app.draft.comments.push(super::Comment {
            path: "src/lib.rs".into(),
            line: 42,
            text: "这里改用语义令牌".into(),
        });
        cx.notify();
    });

    visual.update(|window, cx| {
        window.render_frame(cx);
        let pill = window.find("send-comments");
        assert!(pill.visible(), "暂存批注后应浮出底部 Diff 审查胶囊");
        let bounds = pill.bounds();
        let right_pane_left = px(440.);
        let right_pane_center = (right_pane_left + window.bounds().size.width) / 2.;
        let pill_center = (bounds.left() + bounds.right()) / 2.;
        assert!(
            bounds.left() > right_pane_left,
            "Diff 审查胶囊应浮于右侧面板内：{bounds:?}"
        );
        assert!(
            (pill_center - right_pane_center).abs() <= px(2.),
            "Diff 审查胶囊应在右侧面板水平居中：pill={pill_center:?}, pane={right_pane_center:?}"
        );

        // 点击胶囊应触发 send_comments -> core.prompt（无需外部进程即可验证交互链路）
        window.click("send-comments", cx);
        window.render_frame(cx);
        app.read_with(cx, |app, _| {
            assert!(
                app.error.contains("引擎不存在：mock"),
                "点击审查胶囊应触发 send_comments，实际 error={:?}",
                app.error
            );
        });
    });

    // 清空暂存批注后，审查胶囊应立即收起
    app.update(cx, |app, cx| {
        app.draft.comments.clear();
        cx.notify();
    });
    visual.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("send-comments").is_none());
    });
}

#[gpui_kit::test]
fn window_activation_and_reduce_motion_sync_theme_tokens(cx: &mut TestAppContext) {
    use crate::theme::{
        accent_muted, chrome_fg, focus_halo, is_window_active, motion, rgb, selection_bg,
        ACTIVE_SURFACE, AMBER, INK, REDUCE_MOTION, SECONDARY,
    };

    let fixture = Fixture::new(cx);
    let (_, mut visual) = fixture.open_screen(cx, Screen::Agents, 0);
    visual.update(|window, cx| {
        window.render_frame(cx);
        // 未激活窗口时自动褪色：焦点环隐去、强调色降饱和、顶栏前景色退让
        assert!(!window.is_window_active());
        assert!(!is_window_active());
        assert!(focus_halo().is_empty());
        assert_eq!(chrome_fg(INK), rgb(SECONDARY));
        assert_ne!(accent_muted(AMBER), rgb(AMBER));
        assert_ne!(selection_bg(), rgb(ACTIVE_SURFACE));

        window.activate_window();
    });
    visual.run_until_parked();
    visual.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.is_window_active());
        assert!(is_window_active());
        assert!(!focus_halo().is_empty());
        assert_eq!(chrome_fg(INK), rgb(INK));
        assert_eq!(accent_muted(AMBER), rgb(AMBER));
        assert_eq!(selection_bg(), rgb(ACTIVE_SURFACE));

        // 减弱动态降级：弹簧动画收敛为 150ms 无过冲淡化
        REDUCE_MOTION.set(true);
        assert_eq!(motion::smooth_anim().duration, motion::REDUCE_FADE);
        assert_eq!(motion::snappy_anim().duration, motion::REDUCE_FADE);
        assert!(motion::snappy(0.5) <= 1.0);
        REDUCE_MOTION.set(false);
    });
}
