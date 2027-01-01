use super::*;

const AUTO: CpuVariant = CpuVariant::Auto;
const BASELINE: CpuVariant = CpuVariant::Baseline;
const SSE: CpuVariant = CpuVariant::Sse;

fn setup(no_gpu: bool, cpu_variant: CpuVariant) -> Setup {
    Setup { no_gpu, cpu_variant }
}

const CRASH: Failure = Failure {
    died: true,
    illegal_instruction: false,
    gpu_error: false,
    out_of_memory: false,
};

/// Every setup tried when each attempt fails with `failure`.
fn walk(start: Setup, failure: Failure) -> Vec<String> {
    walk_from(Recovery::with_builds(start, true), failure)
}

fn walk_from(mut recovery: Recovery, failure: Failure) -> Vec<String> {
    let mut steps = vec![recovery.current().label()];
    while let Some(next) = recovery.next(failure) {
        steps.push(next.label());
        assert!(steps.len() < 20, "the walk must end: {steps:?}");
    }
    steps
}

#[test]
fn a_crash_goes_to_the_cpu_and_then_to_lower_builds() {
    assert_eq!(
        walk(setup(false, AUTO), CRASH),
        ["gpu/auto", "cpu/auto", "cpu/auto", "cpu/baseline", "cpu/sse"]
    );
    // Someone who already runs on the CPU gets the lower builds too, after one repeat.
    assert_eq!(
        walk(setup(true, BASELINE), CRASH),
        ["cpu/baseline", "cpu/baseline", "cpu/sse"]
    );
}

#[test]
fn an_engine_with_one_build_does_not_repeat_itself() {
    let one_build = |no_gpu| Recovery::with_builds(setup(no_gpu, AUTO), false);
    assert_eq!(walk_from(one_build(false), CRASH), ["gpu/auto", "cpu/auto"]);
    assert_eq!(walk_from(one_build(true), CRASH), ["cpu/auto"]);
    let illegal = Failure {
        illegal_instruction: true,
        ..CRASH
    };
    assert_eq!(walk_from(one_build(true), illegal), ["cpu/auto"]);
}

#[test]
fn an_illegal_instruction_lowers_the_build_without_a_repeat() {
    let illegal = Failure {
        illegal_instruction: true,
        ..CRASH
    };
    // The CPU step keeps the lowered build instead of going back to the configured one (#1662).
    assert_eq!(
        walk(setup(false, AUTO), illegal),
        ["gpu/auto", "gpu/baseline", "gpu/sse", "cpu/sse"]
    );
    assert_eq!(walk(setup(true, AUTO), illegal), ["cpu/auto", "cpu/baseline", "cpu/sse"]);
}

#[test]
fn a_gpu_crash_after_a_lowered_build_keeps_that_build_on_the_cpu() {
    let mut recovery = Recovery::with_builds(setup(false, AUTO), true);
    let illegal = Failure {
        illegal_instruction: true,
        ..CRASH
    };
    assert_eq!(recovery.next(illegal), Some(setup(false, BASELINE)));
    assert_eq!(recovery.next(CRASH), Some(setup(true, BASELINE)));
}

#[test]
fn only_a_gpu_failure_or_a_crash_is_tried_again() {
    let gpu_error = Failure {
        gpu_error: true,
        ..Failure::default()
    };
    assert_eq!(walk(setup(false, AUTO), gpu_error), ["gpu/auto", "cpu/auto"]);
    // A broken model file, a full disk: the same answer on the CPU.
    assert_eq!(walk(setup(false, AUTO), Failure::default()), ["gpu/auto"]);
    assert_eq!(walk(setup(true, AUTO), Failure::default()), ["cpu/auto"]);
}

#[test]
fn running_out_of_memory_does_not_lower_the_build() {
    let oom = Failure {
        out_of_memory: true,
        ..CRASH
    };
    assert_eq!(walk(setup(false, AUTO), oom), ["gpu/auto", "cpu/auto"]);
    assert_eq!(walk(setup(true, AUTO), oom), ["cpu/auto"]);
}

#[test]
fn a_dying_allocation_is_recognised() {
    assert!(is_out_of_memory("memory allocation of 268435456 bytes failed"));
    assert!(is_out_of_memory(
        "ggml_gallocr_reserve_n_impl: failed to allocate CPU buffer of size 53760000"
    ));
    assert!(!is_out_of_memory(
        "vibe-server process died (exited with code -1073741819 (0xC0000005))"
    ));
}

/// A stand-in engine: a shell script that reports ready on a port this test listens on, and that
/// the test kills with a signal when a load arrives that the scenario says it dies of.
#[cfg(unix)]
mod dying_engine {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    enum Answer {
        Loads,
        Dies { signal: i32 },
        Fails { code: &'static str },
    }

    struct Engine {
        dir: PathBuf,
        binary: PathBuf,
        seen: Arc<Mutex<Vec<String>>>,
    }

    impl Drop for Engine {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Engine {
        async fn start(name: &str, answer: impl Fn(Setup) -> Answer + Send + 'static) -> Self {
            let dir = std::env::temp_dir().join(format!("vibe-dying-engine-{}-{name}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let running = dir.join("running");
            let binary = dir.join("vibe-server");
            let script = format!(
                r#"#!/bin/sh
echo "$$ ${{VIBE_SERVER_CPU_VARIANT:-auto}}" > '{}'
echo '{{"status":"ready","port":{port}}}'
exec sleep 60
"#,
                running.display()
            );
            std::fs::write(&binary, script).unwrap();
            std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();

            let seen = Arc::new(Mutex::new(Vec::new()));
            let log = seen.clone();
            tokio::spawn(async move {
                while let Ok((mut socket, _)) = listener.accept().await {
                    let mut request = String::new();
                    let mut buffer = [0u8; 4096];
                    while !request.contains('}') {
                        match socket.read(&mut buffer).await {
                            Ok(read) if read > 0 => request.push_str(&String::from_utf8_lossy(&buffer[..read])),
                            _ => break,
                        }
                    }
                    let running = std::fs::read_to_string(&running).unwrap();
                    let (pid, variant) = running.trim().split_once(' ').unwrap();
                    let current = setup(
                        request.contains("\"no_gpu\":true"),
                        match variant {
                            "baseline" => BASELINE,
                            "sse" => SSE,
                            _ => AUTO,
                        },
                    );
                    log.lock().unwrap().push(current.label());
                    let (status, body) = match answer(current) {
                        Answer::Loads => ("200 OK", "{}".to_string()),
                        Answer::Fails { code } => (
                            "500 Internal Server Error",
                            format!(r#"{{"error":{{"code":"{code}","message":"no"}}}}"#),
                        ),
                        Answer::Dies { signal } => {
                            let killed = std::process::Command::new("kill")
                                .args([format!("-{signal}"), pid.to_string()])
                                .status();
                            assert!(killed.unwrap().success());
                            continue;
                        }
                    };
                    let length = body.len();
                    let response = format!("HTTP/1.1 {status}\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n{body}");
                    let _ = socket.write_all(response.as_bytes()).await;
                }
            });
            Self { dir, binary, seen }
        }

        async fn load(&self, start: Setup) -> (Result<Loaded>, Option<ServerProcess>) {
            let mut process = None;
            let result = load_with_recovery(
                &mut process,
                Recovery::with_builds(start, true),
                "/models/model.bin",
                None,
                |variant| ServerProcess::spawn(&self.binary, None, 5, variant),
                |_, _| {},
            )
            .await;
            (result, process)
        }

        fn seen(&self) -> Vec<String> {
            self.seen.lock().unwrap().clone()
        }
    }

    const SEGV: i32 = 11;
    const ILL: i32 = 4;

    fn dies_unless(signal: i32, works: impl Fn(Setup) -> bool + Send + 'static) -> impl Fn(Setup) -> Answer + Send {
        move |setup| {
            if works(setup) {
                Answer::Loads
            } else {
                Answer::Dies { signal }
            }
        }
    }

    #[tokio::test]
    async fn a_driver_crash_ends_on_the_cpu_and_blames_the_gpu() {
        let engine = Engine::start("gpu", dies_unless(SEGV, |setup| setup.no_gpu)).await;
        let (loaded, process) = engine.load(setup(false, AUTO)).await;
        let loaded = loaded.unwrap();
        assert_eq!(loaded.setup, setup(true, AUTO));
        assert!(loaded.gpu_failed && loaded.gpu_crashed);
        assert_eq!(engine.seen(), ["gpu/auto", "cpu/auto"]);
        assert!(process.unwrap().is_alive(), "the engine that loaded the model is kept");
    }

    #[tokio::test]
    async fn a_build_that_crashes_on_the_cpu_gives_way_to_a_lower_one() {
        let engine = Engine::start("build", dies_unless(SEGV, |setup| setup.cpu_variant == SSE)).await;
        let (loaded, process) = engine.load(setup(true, AUTO)).await;
        let loaded = loaded.unwrap();
        assert_eq!(loaded.setup, setup(true, SSE));
        assert!(!loaded.gpu_failed);
        assert_eq!(process.unwrap().cpu_variant(), SSE);
        assert_eq!(engine.seen(), ["cpu/auto", "cpu/auto", "cpu/baseline", "cpu/sse"]);
    }

    #[tokio::test]
    async fn one_cpu_crash_after_a_gpu_crash_keeps_the_build() {
        let loads = std::sync::atomic::AtomicU32::new(0);
        let works = move |_| loads.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 2;
        let engine = Engine::start("once", dies_unless(SEGV, works)).await;
        let loaded = engine.load(setup(false, AUTO)).await.0.unwrap();
        assert_eq!(loaded.setup, setup(true, AUTO));
        assert_eq!(engine.seen(), ["gpu/auto", "cpu/auto", "cpu/auto"]);
    }

    #[tokio::test]
    async fn an_engine_the_system_killed_is_not_loaded_again() {
        for (name, no_gpu, seen) in [("killed", true, "cpu/auto"), ("killed-gpu", false, "gpu/auto")] {
            let engine = Engine::start(name, dies_unless(9, |_| false)).await;
            assert!(engine.load(setup(no_gpu, AUTO)).await.0.is_err());
            assert_eq!(engine.seen(), [seen]);
        }
    }

    #[tokio::test]
    async fn the_gpu_is_not_blamed_when_the_cpu_build_was_the_problem() {
        let engine = Engine::start("both", dies_unless(SEGV, |setup| setup.cpu_variant == BASELINE)).await;
        let loaded = engine.load(setup(false, AUTO)).await.0.unwrap();
        assert_eq!(loaded.setup, setup(true, BASELINE));
        assert!(!loaded.gpu_failed && !loaded.gpu_crashed);
    }

    #[tokio::test]
    async fn an_illegal_instruction_keeps_the_gpu() {
        let engine = Engine::start("ill", dies_unless(ILL, |setup| setup.cpu_variant == BASELINE)).await;
        let loaded = engine.load(setup(false, AUTO)).await.0.unwrap();
        assert_eq!(loaded.setup, setup(false, BASELINE));
        assert_eq!(engine.seen(), ["gpu/auto", "gpu/baseline"]);
    }

    #[tokio::test]
    async fn an_engine_that_always_dies_says_what_was_tried() {
        let engine = Engine::start("always", dies_unless(SEGV, |_| false)).await;
        let report = engine.load(setup(false, BASELINE)).await.0.unwrap_err();
        let error = report.downcast_ref::<LoadError>().unwrap();
        assert!(error.died);
        assert!(error.message.starts_with("vibe-server process died during model loading"));
        let tried = "Tried: gpu/baseline signal 11, cpu/baseline signal 11, cpu/baseline signal 11, cpu/sse signal 11";
        assert!(error.message.ends_with(tried), "{}", error.message);
    }

    #[tokio::test]
    async fn an_error_that_is_not_the_gpus_is_reported_at_once() {
        let engine = Engine::start("model", |_| Answer::Fails {
            code: "unsupported_model",
        })
        .await;
        let report = engine.load(setup(false, AUTO)).await.0.unwrap_err();
        let error = report.downcast_ref::<LoadError>().unwrap();
        assert_eq!((error.code.as_str(), error.message.as_str()), ("unsupported_model", "no"));
        assert_eq!(engine.seen(), ["gpu/auto"]);
    }

    #[tokio::test]
    async fn a_gpu_out_of_memory_is_not_remembered_as_a_crash() {
        let engine = Engine::start("oom", |setup| {
            if setup.no_gpu {
                Answer::Loads
            } else {
                Answer::Fails {
                    code: "gpu_out_of_memory",
                }
            }
        })
        .await;
        let loaded = engine.load(setup(false, AUTO)).await.0.unwrap();
        assert!(loaded.gpu_failed && !loaded.gpu_crashed);
    }
}
