#![cfg(all(feature = "cli", feature = "test-util"))]

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::process::{Command as Proc, Output, Stdio};
use std::time::{Duration, Instant};

use clap::{CommandFactory, Parser};
use insta::{assert_json_snapshot, assert_snapshot};
use serde_json::{Value, json};
use wizlight::cli::{Cli, Command, Target, render_failure};
use wizlight::mock::{MockBulb, Personality};
use wizlight::{DEFAULT_WAIT, RetryPolicy, Scene};

/// Runs the real binary, which is the only way to observe an exit code.
fn wizlight(args: &[&str]) -> Output {
    Proc::new(env!("CARGO_BIN_EXE_wizlight"))
        .args(args)
        .output()
        .expect("the binary was built by the test harness")
}

/// Runs a command that would otherwise broadcast onto the real LAN.
///
/// Every scan in this file is aimed at loopback and given a short window, so
/// that the suite neither shouts at whatever network the machine is on nor
/// waits five seconds a time to hear nothing back.
fn scan(args: &[&str]) -> Output {
    scan_at("127.0.0.1", "0.05", args, &[])
}

/// [`scan`] with an environment variable set for the run.
fn scan_with_env(args: &[&str], key: &str, value: &str) -> Output {
    scan_at("127.0.0.1", "0.05", args, &[(key, value)])
}

fn scan_at(broadcast: &str, wait: &str, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut full = vec!["--broadcast", broadcast, "--wait", wait];
    full.extend_from_slice(args);
    let mut proc = Proc::new(env!("CARGO_BIN_EXE_wizlight"));
    proc.args(&full);
    for (key, value) in env {
        proc.env(key, value);
    }
    proc.output()
        .expect("the binary was built by the test harness")
}

fn target(name: &str) -> Target {
    Target {
        target: Some(name.parse().expect("a valid target")),
        all: false,
    }
}

#[test]
fn global_flags_and_subcommand_are_parsed() {
    let cli = Cli::try_parse_from([
        "wizlight",
        "--json",
        "--timeout",
        "7",
        "--broadcast",
        "192.168.1.255:38899",
        "discover",
    ])
    .expect("discover should parse");

    assert!(cli.json);
    assert_eq!(cli.timeout, Duration::from_secs(7));
    assert_eq!(
        cli.broadcast,
        ["192.168.1.255:38899".parse().expect("a socket address")]
    );
    assert_eq!(cli.command, Command::Discover);
}

#[test]
fn a_broadcast_address_may_omit_the_port_and_may_repeat() {
    // Bulbs are only ever on 38899, so requiring it would be ceremony; a
    // multi-homed host needs one address per subnet, so one is not enough.
    let cli = Cli::try_parse_from([
        "wizlight",
        "--broadcast",
        "192.168.0.255",
        "--broadcast",
        "10.0.0.255",
        "discover",
    ])
    .expect("both parse");

    let ports: Vec<u16> = cli.broadcast.iter().map(|addr| addr.port()).collect();
    assert_eq!(ports, [wizlight::PORT, wizlight::PORT]);
    let ips: Vec<String> = cli
        .broadcast
        .iter()
        .map(|addr| addr.ip().to_string())
        .collect();
    assert_eq!(ips, ["192.168.0.255", "10.0.0.255"]);
}

#[test]
fn durations_may_be_fractional_and_may_not_be_negative() {
    let cli = Cli::try_parse_from(["wizlight", "--wait", "0.25", "discover"]).expect("parses");
    assert_eq!(cli.wait, Duration::from_millis(250));

    // Rejected by the parser, so it is a usage error rather than a run that
    // fails much later for a reason nobody connects to the flag.
    assert!(Cli::try_parse_from(["wizlight", "--timeout", "-1", "discover"]).is_err());
    assert!(Cli::try_parse_from(["wizlight", "--wait", "soon", "discover"]).is_err());
}

#[test]
fn the_scan_window_defaults_to_the_measured_one() {
    // Asserted against the library constant rather than a literal: five
    // seconds is what a scan needs to stop coming back a bulb short, and the
    // flag's default must not drift away from it.
    let cli = Cli::try_parse_from(["wizlight", "discover"]).expect("parses");
    assert_eq!(cli.wait, DEFAULT_WAIT);
}

#[test]
fn the_cli_is_more_patient_than_the_library_default() {
    // The library's 500 ms is measured at close range; the same bulb across a
    // flat has a round trip past a second. Everything else about the policy is
    // the library's.
    let cli = Cli::try_parse_from(["wizlight", "discover"]).expect("parses");
    let policy = cli.policy();
    let default = RetryPolicy::default();

    assert_eq!(policy.attempt_timeout, Duration::from_secs(2));
    assert!(policy.attempt_timeout > default.attempt_timeout);
    assert_eq!(policy.attempts, default.attempts);
    assert_eq!(policy.min_interval, default.min_interval);
}

#[test]
fn a_target_is_parsed_and_reported_by_the_command() {
    let cli = Cli::try_parse_from(["wizlight", "status", "192.168.0.5"]).expect("status parses");
    assert_eq!(cli.command, Command::Status(target("192.168.0.5")));
    assert_eq!(cli.command.name(), "status");
    assert_eq!(cli.command.target(), Some("192.168.0.5"));
    assert_eq!(Command::Discover.target(), None);
}

#[test]
fn a_global_flag_is_accepted_after_the_subcommand() {
    let cli = Cli::try_parse_from(["wizlight", "status", "192.168.0.5", "--json"])
        .expect("global flags are global");
    assert!(cli.json);
}

#[test]
fn output_renderer_formats_typed_data_as_json() {
    let json = wizlight::cli::render_json(&serde_json::json!({"ok": true, "value": 3}));
    assert_eq!(json.trim(), "{\"ok\":true,\"value\":3}");
}

#[test]
fn a_human_failure_is_a_plain_line_not_json() {
    let rendered = render_failure(Some(&Command::Status(target("1.2.3.4"))), "boom", false);
    assert_snapshot!(rendered, @"error: boom");
}

#[test]
fn a_json_failure_carries_the_command_and_target() {
    let rendered = render_failure(Some(&Command::Status(target("1.2.3.4"))), "boom", true);
    let value: Value = serde_json::from_str(&rendered).expect("valid JSON");
    assert_json_snapshot!(value, @r#"
    {
      "command": "status",
      "error": "boom",
      "ok": false,
      "target": "1.2.3.4"
    }
    "#);

    // A command with no target still produces the key, as null.
    let rendered = render_failure(Some(&Command::Discover), "boom", true);
    let value: Value = serde_json::from_str(&rendered).expect("valid JSON");
    assert_json_snapshot!(value, @r#"
    {
      "command": "discover",
      "error": "boom",
      "ok": false,
      "target": null
    }
    "#);
}

#[tokio::test(flavor = "multi_thread")]
async fn bench_ramps_rate_probes_latency_and_interpolation_and_restores_state() {
    let bulb = MockBulb::builder()
        .mac("9877d5230f0a")
        .pilot(serde_json::json!({
            "mac": "9877d5230f0a",
            "state": true,
            "r": 255,
            "g": 80,
            "b": 0,
            "dimming": 40,
            "sceneId": 0,
            "rssi": -52
        }))
        .start()
        .await;
    let addr = bulb.addr().to_string();

    let human = against(
        &bulb,
        &addr,
        &[
            "bench",
            "--min-rate",
            "10",
            "--max-rate",
            "20",
            "--steps",
            "2",
            "--hold",
            "0.05",
        ],
    )
    .await;
    assert_eq!(human.status.code(), Some(0));
    let stdout = String::from_utf8(human.stdout).expect("utf-8");
    assert!(stdout.contains("ESP25_SHRGB_01"), "{stdout}");
    assert!(stdout.contains("rate (Hz)"), "{stdout}");
    assert!(stdout.contains("latency"), "{stdout}");
    assert!(stdout.contains("interpolate"), "{stdout}");
    assert!(stdout.contains("restored      yes"), "{stdout}");
    let stderr = String::from_utf8(human.stderr).expect("utf-8");
    assert!(
        stderr.contains("warning: benchmarking will visibly flash"),
        "{stderr}"
    );

    let mut json = stdout_json(
        &against(
            &bulb,
            &addr,
            &[
                "--json",
                "bench",
                "--min-rate",
                "10",
                "--max-rate",
                "20",
                "--steps",
                "2",
                "--hold",
                "0.05",
            ],
        )
        .await,
    );
    json["target"] = json!("<target>");
    for step in json["result"]["rate_sweep"].as_array_mut().expect("steps") {
        assert!(step["rtt_ms"]["median"].is_number(), "{step:?}");
        step["rtt_ms"] = json!("<rtt>");
    }
    json["result"]["latency_probe"]["socket_rtt_ms"] = json!("<rtt>");
    json["result"]["interpolation_probe"]["abrupt_step"]["socket_rtt_ms"] = json!("<rtt>");
    json["result"]["interpolation_probe"]["rapid_alternation"]["socket_rtt_ms"] = json!("<rtt>");
    assert_json_snapshot!(json, @r#"
    {
      "command": "bench",
      "ok": true,
      "result": {
        "config": {
          "hold_ms": 50,
          "max_rate_hz": 20.0,
          "method": "setPilot",
          "min_rate_hz": 10.0,
          "mode": "auto",
          "steps": 2
        },
        "device": {
          "class": "RGB",
          "firmware": "1.38.0",
          "mac": "9877d5230f0a",
          "model": "ESP25_SHRGB_01",
          "rssi": -52
        },
        "interpolation_probe": {
          "abrupt_step": {
            "inferred_drops": 0,
            "pattern": "red_to_blue_step",
            "responses": 1,
            "sent": 1,
            "socket_rtt_ms": "<rtt>"
          },
          "procedure": "At >=120 fps, <=1 intermediate frame on INTERPOLATION_STEP indicates a hardware snap; >=2 monotonic intermediate frames indicates an internal ramp of (frames / fps) seconds. A steady blend during INTERPOLATION_ALT indicates the ramp time constant exceeds 1 / (2 * rate_hz).",
          "rapid_alternation": {
            "inferred_drops": 0,
            "loss_pct": 0.0,
            "pattern": "red_blue_alternation",
            "rate_hz": 20.0,
            "responses": 4,
            "sent": 4,
            "socket_rtt_ms": "<rtt>"
          }
        },
        "latency_probe": {
          "inferred_drops": 0,
          "pattern": "black_to_white_step",
          "procedure": "Film the terminal stderr LATENCY_STEP marker and the bulb together at >=120 fps; packet-to-photon latency_ms = (first_lit_frame - marker_frame) * (1000 / fps).",
          "responses": 1,
          "sent": 1,
          "socket_rtt_ms": "<rtt>",
          "trials": 1
        },
        "rate_sweep": [
          {
            "inferred_drops": 0,
            "interval_ms": 100.0,
            "loss_pct": 0.0,
            "rate_hz": 10.0,
            "responses": 1,
            "rtt_ms": "<rtt>",
            "sent": 1
          },
          {
            "inferred_drops": 0,
            "interval_ms": 50.0,
            "loss_pct": 0.0,
            "rate_hz": 20.0,
            "responses": 1,
            "rtt_ms": "<rtt>",
            "sent": 1
          }
        ],
        "restored": true
      },
      "target": "<target>"
    }
    "#);

    // Pre-bench state was restored after both runs.
    let restored = bulb.pilot();
    assert_eq!(restored["state"], Value::Bool(true));
    assert_eq!(restored["r"], 255);
    assert_eq!(restored["g"], 80);
    assert_eq!(restored["b"], 0);
    assert_eq!(restored["dimming"], 40);
}

#[test]
fn bench_rejects_invalid_rate_and_step_arguments() {
    for args in [
        &["bench", "192.168.0.5", "--min-rate", "0"][..],
        &["bench", "192.168.0.5", "--max-rate", "-5"][..],
        &["bench", "192.168.0.5", "--steps", "0"][..],
        &["bench", "192.168.0.5", "--hold", "0"][..],
        &[
            "bench",
            "192.168.0.5",
            "--min-rate",
            "40",
            "--max-rate",
            "10",
        ][..],
        &["bench", "192.168.0.5", "--rates", "0,5"][..],
        &[
            "bench",
            "192.168.0.5",
            "--rates",
            "1,2,4",
            "--min-rate",
            "1",
        ][..],
        &["bench", "192.168.0.5", "--pulse-durations", "0,100"][..],
        &["bench", "192.168.0.5", "--pulse-delta", "0"][..],
    ] {
        let output = wizlight(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn bench_supports_explicit_rates_dimming_set_state_and_pulse_sweeps() {
    let bulb = MockBulb::builder()
        .mac("9877d5230f0a")
        .pilot(serde_json::json!({
            "mac": "9877d5230f0a",
            "state": true,
            "sceneId": 11,
            "temp": 2700,
            "dimming": 75,
            "rssi": -50
        }))
        .start()
        .await;
    let addr = bulb.addr().to_string();

    let json = stdout_json(
        &against(
            &bulb,
            &addr,
            &[
                "--json",
                "bench",
                "--mode",
                "set-state",
                "--rates",
                "2,4,8",
                "--hold",
                "0.05",
                "--pulse-durations",
                "50,150",
                "--pulse-delta",
                "-60",
            ],
        )
        .await,
    );
    assert_eq!(json["ok"], Value::Bool(true));
    assert_eq!(json["result"]["config"]["mode"], "set_state");
    assert_eq!(json["result"]["config"]["method"], "setState");
    let steps = json["result"]["rate_sweep"].as_array().expect("rate steps");
    let rates: Vec<f64> = steps
        .iter()
        .map(|s| s["rate_hz"].as_f64().unwrap())
        .collect();
    assert_eq!(rates, vec![2.0, 4.0, 8.0]);
    assert_eq!(
        json["result"]["interpolation_probe"]["abrupt_step"]["pattern"],
        "dim_10_to_100_step"
    );
    let pulses = json["result"]["pulse_sweep"]
        .as_array()
        .expect("pulse steps");
    assert_eq!(pulses.len(), 2);
    assert_eq!(pulses[0]["delta"], -60);
    assert_eq!(pulses[0]["duration_ms"], 50);
    assert_eq!(pulses[0]["responses"], 1);
    assert_eq!(pulses[1]["duration_ms"], 150);
    assert_eq!(pulses[1]["responses"], 1);
    assert_eq!(json["result"]["restored"], Value::Bool(true));
    assert_eq!(bulb.pilot()["sceneId"], 11);
    assert_eq!(bulb.pilot()["dimming"], 75);
}

#[tokio::test(flavor = "multi_thread")]
async fn pulse_command_sends_pulse_and_rejects_non_dimmable_devices() {
    let bulb = MockBulb::start().await;
    let addr = bulb.addr().to_string();

    let human = against(
        &bulb,
        &addr,
        &["pulse", "--delta", "-80", "--duration", "150"],
    )
    .await;
    assert_eq!(human.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(human.stdout).unwrap().trim(),
        "pulse -80%  150 ms"
    );

    let json = stdout_json(
        &against(
            &bulb,
            &addr,
            &["--json", "pulse", "--delta", "50", "--duration", "200"],
        )
        .await,
    );
    assert_eq!(json["ok"], Value::Bool(true));
    assert_eq!(json["command"], "pulse");
    assert_eq!(json["result"]["delta"], 50);
    assert_eq!(json["result"]["duration"], 200);

    // A smart socket has no brightness feature, so `pulse` fails cleanly.
    let socket = MockBulb::builder()
        .personality(Personality::socket())
        .start()
        .await;
    let sock_addr = socket.addr().to_string();
    let failed = against(
        &socket,
        &sock_addr,
        &["pulse", "--delta", "-50", "--duration", "100"],
    )
    .await;
    assert_eq!(failed.status.code(), Some(1));
    let stderr = String::from_utf8(failed.stderr).unwrap();
    assert!(stderr.contains("cannot pulse brightness"), "{stderr}");

    // Usage errors for invalid delta or duration.
    for bad in [
        &["pulse", "192.168.0.5", "--delta", "0", "--duration", "100"][..],
        &[
            "pulse",
            "192.168.0.5",
            "--delta",
            "-101",
            "--duration",
            "100",
        ][..],
        &["pulse", "192.168.0.5", "--delta", "-50", "--duration", "0"][..],
    ] {
        assert_eq!(wizlight(bad).status.code(), Some(2), "{bad:?}");
    }
}

/// A bulb that is there and will not answer, so a command times out rather
/// than failing to find anything. A closed port would be quicker, but Windows
/// turns the resulting ICMP into a socket error and the failure would no
/// longer be the one being tested.
async fn deaf_bulb() -> MockBulb {
    let bulb = MockBulb::start().await;
    bulb.drop_next(usize::MAX);
    bulb
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failure_goes_to_stderr_and_stdout_stays_empty() {
    let bulb = deaf_bulb().await;
    let addr = bulb.addr().to_string();

    let output =
        tokio::task::spawn_blocking(move || wizlight(&["--timeout", "0.05", "status", &addr]))
            .await
            .expect("the command ran");

    assert_eq!(output.status.code(), Some(4), "a timeout has its own code");
    assert!(
        output.stdout.is_empty(),
        "results go to stdout, errors do not"
    );

    let stderr = String::from_utf8(output.stderr).expect("utf-8");
    assert!(stderr.starts_with("error: "), "{stderr}");
    assert!(stderr.contains("getPilot"), "{stderr}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_json_failure_goes_to_stderr_as_json_and_only_once() {
    let bulb = deaf_bulb().await;
    let addr = bulb.addr().to_string();
    let target = addr.clone();

    let output = tokio::task::spawn_blocking(move || {
        wizlight(&["--json", "--timeout", "0.05", "status", &addr])
    })
    .await
    .expect("the command ran");

    assert_eq!(output.status.code(), Some(4));
    assert!(
        output.stdout.is_empty(),
        "results go to stdout, errors do not"
    );

    let stderr = String::from_utf8(output.stderr).expect("utf-8");
    assert_eq!(stderr.lines().count(), 1, "rendered twice: {stderr}");

    let value: Value = serde_json::from_str(stderr.trim()).expect("stderr is JSON under --json");
    assert_eq!(value["ok"], Value::Bool(false));
    assert_eq!(value["command"], "status");
    assert_eq!(value["target"], target);
}

/// Long enough for a loopback registration and the `getSystemConfig` that
/// follows it, short enough that the suite stays quick.
const SCAN: &str = "0.4";

#[tokio::test(flavor = "multi_thread")]
async fn discover_lists_what_answered() {
    let bulb = MockBulb::builder().mac("9877d5230f0a").start().await;
    let addr = bulb.addr().to_string();

    let output = tokio::task::spawn_blocking(move || scan_at(&addr, SCAN, &["discover"], &[]))
        .await
        .expect("the scan ran");

    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8(output.stdout).expect("utf-8");

    // MAC first: it is the column worth copying, being the only identity that
    // survives a DHCP lease.
    assert_snapshot!(
        stdout.trim(),
        @"9877d5230f0a  127.0.0.1  ESP25_SHRGB_01  1.38.0"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn discover_json_carries_the_envelope_and_one_object_per_bulb() {
    let bulb = MockBulb::builder().mac("9877d5230f0a").start().await;
    let addr = bulb.addr().to_string();
    let port = bulb.port();

    let output =
        tokio::task::spawn_blocking(move || scan_at(&addr, SCAN, &["--json", "discover"], &[]))
            .await
            .expect("the scan ran");

    let stdout = String::from_utf8(output.stdout).expect("utf-8");
    let mut value: Value =
        serde_json::from_str(stdout.trim()).expect("stdout is JSON under --json");
    assert_eq!(value["result"][0]["port"], port);
    value["result"][0]["port"] = json!("<ephemeral>");

    assert_json_snapshot!(value, @r#"
    {
      "command": "discover",
      "ok": true,
      "result": [
        {
          "firmware": "1.38.0",
          "ip": "127.0.0.1",
          "mac": "9877d5230f0a",
          "model": "ESP25_SHRGB_01",
          "port": "<ephemeral>"
        }
      ],
      "target": null
    }
    "#);
}

#[tokio::test(flavor = "multi_thread")]
async fn discover_finding_nothing_is_a_success_with_an_empty_list() {
    // A scan answers a question, and "nobody is out there" is an answer. It is
    // acting on a bulb that is not there that deserves a non-zero exit.
    let output = tokio::task::spawn_blocking(|| scan(&["--json", "discover"]))
        .await
        .expect("the scan ran");

    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8(output.stdout).expect("utf-8");
    let value: Value = serde_json::from_str(stdout.trim()).expect("JSON");
    assert_json_snapshot!(value, @r#"
    {
      "command": "discover",
      "ok": true,
      "result": [],
      "target": null
    }
    "#);

    let human = String::from_utf8(scan(&["discover"]).stdout).expect("utf-8");
    assert_snapshot!(human.trim(), @"no bulbs answered in 0.1s");
}

#[tokio::test(flavor = "multi_thread")]
async fn discover_reports_a_bulb_that_will_not_describe_itself() {
    // `getSystemConfig` is a courtesy, not a condition of existing. Firmware
    // old enough to lack it answers the registration perfectly well, and a
    // listing that hid those bulbs would be worse than one with gaps in it.
    let bulb = MockBulb::builder()
        .personality(Personality::rgb().with_system_config(
            r#"{"env":"pro","error":{"code":-32601,"message":"Method not found"}}"#,
        ))
        .mac("9877d523a4da")
        .start()
        .await;
    let addr = bulb.addr().to_string();

    let output =
        tokio::task::spawn_blocking(move || scan_at(&addr, SCAN, &["--json", "discover"], &[]))
            .await
            .expect("the scan ran");

    let stdout = String::from_utf8(output.stdout).expect("utf-8");
    let mut value: Value = serde_json::from_str(stdout.trim()).expect("JSON");
    value["result"][0]["port"] = json!("<ephemeral>");
    assert_json_snapshot!(value, @r#"
    {
      "command": "discover",
      "ok": true,
      "result": [
        {
          "firmware": null,
          "ip": "127.0.0.1",
          "mac": "9877d523a4da",
          "model": null,
          "port": "<ephemeral>"
        }
      ],
      "target": null
    }
    "#);

    // The human column is a dash rather than the word "null".
    let addr = bulb.addr().to_string();
    let human = String::from_utf8(
        tokio::task::spawn_blocking(move || scan_at(&addr, SCAN, &["discover"], &[]))
            .await
            .expect("the scan ran")
            .stdout,
    )
    .expect("utf-8");
    assert_snapshot!(human.trim(), @"9877d523a4da  127.0.0.1  -  -");
}

/// Runs a command against a bulb, addressing it by whatever `target` says.
///
/// `--broadcast` points any scan at the mock rather than at the LAN, and the
/// windows are short because everything here is loopback.
async fn against(bulb: &MockBulb, target: &str, args: &[&str]) -> Output {
    let addr = bulb.addr().to_string();
    let target = target.to_owned();
    let mut owned: Vec<String> = vec![
        "--broadcast".into(),
        addr,
        "--wait".into(),
        SCAN.into(),
        "--timeout".into(),
        "0.5".into(),
    ];
    owned.extend(args.iter().map(|arg| (*arg).to_string()));
    owned.push(target);

    tokio::task::spawn_blocking(move || {
        let borrowed: Vec<&str> = owned.iter().map(String::as_str).collect();
        wizlight(&borrowed)
    })
    .await
    .expect("the command ran")
}

/// Lets a bulb answer the scan, then stops it answering anything else.
async fn goes_quiet_once_scanned(bulb: &MockBulb) {
    for _ in 0..400 {
        if !bulb.requests().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    bulb.drop_next(usize::MAX);
}

fn stdout_json(output: &Output) -> Value {
    let stdout = std::str::from_utf8(&output.stdout).expect("utf-8");
    serde_json::from_str(stdout.trim()).unwrap_or_else(|err| panic!("{err}: {stdout}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn status_reports_what_the_bulb_says_it_is_doing() {
    let bulb = MockBulb::builder()
        .mac("9877d5230f0a")
        .pilot(serde_json::json!({
            "state": true, "r": 255, "g": 80, "b": 0, "dimming": 40, "sceneId": 0, "rssi": -52
        }))
        .start()
        .await;
    let addr = bulb.addr().to_string();

    let human = against(&bulb, &addr, &["status"]).await;
    assert_eq!(human.status.code(), Some(0));
    let line = String::from_utf8(human.stdout).expect("utf-8");
    assert_snapshot!(line.trim(), @"on  rgb 255,80,0  40%  -52 dBm");

    let mut json = stdout_json(&against(&bulb, &addr, &["--json", "status"]).await);
    assert_eq!(json["target"], addr);
    json["target"] = json!("<target>");
    assert_json_snapshot!(json, @r#"
    {
      "command": "status",
      "ok": true,
      "result": {
        "b": 0,
        "dimming": 40,
        "g": 80,
        "r": 255,
        "rssi": -52,
        "sceneId": 0,
        "state": true
      },
      "target": "<target>"
    }
    "#);
}

#[tokio::test(flavor = "multi_thread")]
async fn status_names_a_running_scene() {
    let bulb = MockBulb::builder()
        .pilot(serde_json::json!({"state": true, "sceneId": 4, "speed": 100, "dimming": 100}))
        .start()
        .await;
    let addr = bulb.addr().to_string();

    let human = String::from_utf8(against(&bulb, &addr, &["status"]).await.stdout).expect("utf-8");
    assert_snapshot!(human.trim(), @"on  scene Party (4)  100%  speed 100");

    let mut json = stdout_json(&against(&bulb, &addr, &["--json", "status"]).await);
    json["target"] = json!("<target>");
    assert_json_snapshot!(json, @r#"
    {
      "command": "status",
      "ok": true,
      "result": {
        "dimming": 100,
        "scene": "Party",
        "sceneId": 4,
        "speed": 100,
        "state": true
      },
      "target": "<target>"
    }
    "#);
}

#[tokio::test(flavor = "multi_thread")]
async fn info_describes_the_model_and_what_it_can_do() {
    let bulb = MockBulb::start().await;
    let addr = bulb.addr().to_string();

    let human = String::from_utf8(against(&bulb, &addr, &["info"]).await.stdout).expect("utf-8");
    assert_snapshot!(human.trim(), @r"
    model        ESP25_SHRGB_01
    firmware     1.38.0
    class        RGB Tunable (RGB)
    kelvin       2200-6500 K
    can          colour, tunable white, scenes, dimming
    scenes       39
    derived from ModuleName
    ");

    let mut json = stdout_json(&against(&bulb, &addr, &["--json", "info"]).await);
    json["target"] = json!("<target>");
    assert_json_snapshot!(json, @r#"
    {
      "command": "info",
      "ok": true,
      "result": {
        "class": "RGB",
        "derivation": "module_name",
        "description": "RGB Tunable",
        "fan_speed_range": null,
        "features": {
          "brightness": true,
          "color": true,
          "color_tmp": true,
          "dual_head": false,
          "effect": true,
          "fan": false,
          "fan_breeze_mode": false,
          "fan_reverse": false
        },
        "fw_version": "1.38.0",
        "kelvin_range": {
          "max": 6500,
          "min": 2200
        },
        "module_name": "ESP25_SHRGB_01",
        "scenes": 39,
        "white_channels": 1,
        "white_to_color_ratio": 80
      },
      "target": "<target>"
    }
    "#);
}

#[tokio::test(flavor = "multi_thread")]
async fn scenes_lists_only_what_that_class_plays() {
    // A tunable white bulb has no colour, so the colour-only scenes are not
    // offered to it. Printing the whole table would be the easy thing to do
    // and would be wrong.
    let colour = MockBulb::start().await;
    let white = MockBulb::builder()
        .personality(Personality::tunable_white())
        .start()
        .await;
    let dw = MockBulb::builder()
        .personality(Personality::dimmable_white())
        .start()
        .await;
    let colour_addr = colour.addr().to_string();
    let white_addr = white.addr().to_string();
    let dw_addr = dw.addr().to_string();

    let listed =
        String::from_utf8(against(&colour, &colour_addr, &["scenes"]).await.stdout).expect("utf-8");
    assert_snapshot!(listed.trim_end(), @r"
      1  Ocean
      2  Romance
      3  Sunset
      4  Party
      5  Fireplace
      6  Cozy
      7  Forest
      8  Pastel colors
      9  Wake up
     10  Bedtime
     11  Warm white
     12  Daylight
     13  Cool white
     14  Night light
     15  Focus
     16  Relax
     17  True colors
     18  TV time
     19  Plant growth
     20  Spring
     21  Summer
     22  Fall
     23  Deep dive
     24  Jungle
     25  Mojito
     26  Club
     27  Christmas
     28  Halloween
     29  Candlelight
     30  Golden white
     31  Pulse
     32  Steampunk
     33  Diwali
     34  White
     35  Alarm
     36  Snowy sky
     38  Soft white
     39  Crisp white
     40  Dim-to-warm
    ");

    let listed =
        String::from_utf8(against(&white, &white_addr, &["scenes"]).await.stdout).expect("utf-8");
    assert_snapshot!(listed.trim_end(), @r"
      6  Cozy
      9  Wake up
     10  Bedtime
     11  Warm white
     12  Daylight
     13  Cool white
     14  Night light
     15  Focus
     16  Relax
     18  TV time
     29  Candlelight
     30  Golden white
     31  Pulse
     32  Steampunk
     33  Diwali
     35  Alarm
     40  Dim-to-warm
    ");

    let mut json = stdout_json(&against(&dw, &dw_addr, &["--json", "scenes"]).await);
    json["target"] = json!("<target>");
    assert_json_snapshot!(json, @r#"
    {
      "command": "scenes",
      "ok": true,
      "result": [
        {
          "adjustable": {
            "dimming": false,
            "speed": false
          },
          "animates": true,
          "category": "progressive",
          "id": 9,
          "name": "Wake up"
        },
        {
          "adjustable": {
            "dimming": true,
            "speed": false
          },
          "animates": true,
          "category": "progressive",
          "id": 10,
          "name": "Bedtime"
        },
        {
          "adjustable": {
            "dimming": true,
            "speed": false
          },
          "animates": false,
          "category": "white",
          "id": 13,
          "name": "Cool white"
        },
        {
          "adjustable": {
            "dimming": false,
            "speed": false
          },
          "animates": false,
          "category": "functional",
          "id": 14,
          "name": "Night light"
        },
        {
          "adjustable": {
            "dimming": true,
            "speed": false
          },
          "animates": true,
          "category": "dynamic",
          "id": 29,
          "name": "Candlelight"
        },
        {
          "adjustable": {
            "dimming": true,
            "speed": true
          },
          "animates": true,
          "category": "dynamic",
          "id": 30,
          "name": "Golden white"
        },
        {
          "adjustable": {
            "dimming": true,
            "speed": true
          },
          "animates": true,
          "category": "dynamic",
          "id": 31,
          "name": "Pulse"
        },
        {
          "adjustable": {
            "dimming": true,
            "speed": true
          },
          "animates": true,
          "category": "dynamic",
          "id": 32,
          "name": "Steampunk"
        },
        {
          "adjustable": {
            "dimming": true,
            "speed": true
          },
          "animates": true,
          "category": "dynamic",
          "id": 33,
          "name": "Diwali"
        },
        {
          "adjustable": {
            "dimming": true,
            "speed": false
          },
          "animates": false,
          "category": "white",
          "id": 34,
          "name": "White"
        },
        {
          "adjustable": {
            "dimming": false,
            "speed": false
          },
          "animates": true,
          "category": "dynamic",
          "id": 35,
          "name": "Alarm"
        }
      ],
      "target": "<target>"
    }
    "#);
}

#[tokio::test(flavor = "multi_thread")]
async fn on_sends_the_colour_it_was_given() {
    let bulb = MockBulb::start().await;
    let addr = bulb.addr().to_string();

    let output = against(&bulb, &addr, &["on", "--rgb", "255,80,0", "-b", "40"]).await;
    assert_eq!(output.status.code(), Some(0));

    let request = bulb.last_request().expect("a write arrived");
    assert_eq!(request["method"], "setPilot");
    assert_eq!(request["params"]["state"], Value::Bool(true));
    assert_eq!(request["params"]["r"], 255);
    assert_eq!(request["params"]["g"], 80);
    assert_eq!(request["params"]["b"], 0);
    assert_eq!(request["params"]["dimming"], 40);
}

#[tokio::test(flavor = "multi_thread")]
async fn hsv_is_converted_because_the_protocol_has_none() {
    let bulb = MockBulb::start().await;
    let addr = bulb.addr().to_string();

    // Pure red at full saturation and value.
    against(&bulb, &addr, &["on", "--hsv", "0,100,100"]).await;
    let request = bulb.last_request().expect("a write arrived");
    assert_eq!(request["params"]["r"], 255);
    assert_eq!(request["params"]["g"], 0);
    assert_eq!(request["params"]["b"], 0);

    // Half value halves the channels; it is not the bulb's own dimming, which
    // is not sent at all here.
    against(&bulb, &addr, &["on", "--hsv", "120,100,50"]).await;
    let request = bulb.last_request().expect("a write arrived");
    assert_eq!(request["params"]["g"], 128);
    assert_eq!(request["params"]["dimming"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_white_emitters_compose_with_a_colour() {
    // `r`/`g`/`b` and `c`/`w` are halves of one colour mode, so this is one
    // request with five channels in it — the same request a single
    // `--rgbww R,G,B,C,W` flag would have produced.
    let bulb = MockBulb::start().await;
    let addr = bulb.addr().to_string();

    let output = against(
        &bulb,
        &addr,
        &[
            "--json", "on", "--rgb", "255,80,0", "--cold", "12", "--warm", "34",
        ],
    )
    .await;
    assert_eq!(output.status.code(), Some(0));

    let request = bulb.last_request().expect("a write arrived");
    assert_eq!(request["params"]["r"], 255);
    assert_eq!(request["params"]["g"], 80);
    assert_eq!(request["params"]["b"], 0);
    assert_eq!(request["params"]["c"], 12);
    assert_eq!(request["params"]["w"], 34);

    // Reported back under the bulb's own keys, so a request lines up against
    // the `c`/`w` a later `status` prints.
    let json = stdout_json(&output);
    assert_eq!(json["result"]["c"], 12);
    assert_eq!(json["result"]["w"], 34);

    // `--hsv` is a spelling of the same triple, so it composes too.
    against(&bulb, &addr, &["on", "--hsv", "0,100,100", "--warm", "64"]).await;
    let request = bulb.last_request().expect("a write arrived");
    assert_eq!(request["params"]["r"], 255);
    assert_eq!(request["params"]["w"], 64);
    assert_eq!(request["params"]["c"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_white_emitter_can_be_sent_on_its_own() {
    // Measured: this is a white-*only* request. The five channels are one
    // instruction and a write replaces all of them, so the colour goes dark
    // rather than staying underneath — which is also why the flag pair beats
    // a five-value tuple, since `--rgb 0,0,0 --warm 128` says the same thing
    // the long way round.
    let bulb = MockBulb::start().await;
    let addr = bulb.addr().to_string();

    against(&bulb, &addr, &["on", "--rgb", "255,80,0"]).await;
    let output = against(&bulb, &addr, &["set", "--warm", "128"]).await;
    assert_eq!(output.status.code(), Some(0));

    let request = bulb.last_request().expect("a write arrived");
    assert_eq!(request["method"], "setState");
    assert_eq!(request["params"]["w"], 128);
    assert_eq!(request["params"]["r"], Value::Null);

    let json = stdout_json(&against(&bulb, &addr, &["--json", "status"]).await);
    assert_eq!(json["result"]["w"], 128);
    assert_eq!(json["result"]["r"], 0, "the colour it replaced went dark");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_colour_with_nothing_lit_in_it_is_refused_before_it_is_sent() {
    // Measured on `ESP25_SHRGB_01` fw 1.38.0: an all-zero channel group is
    // discarded, and the bulb's own answer is no help. `set --warm 0` at
    // least fails, with a bare -32600 naming nothing; `on --warm 0` carries a
    // `state` as well, so the bulb answers `success` having ignored the
    // colour completely. Both are usage errors here instead.
    let bulb = MockBulb::start().await;
    let addr = bulb.addr().to_string();

    for args in [
        vec!["on", "--rgb", "0,0,0"],
        vec!["set", "--rgb", "0,0,0"],
        vec!["on", "--warm", "0"],
        vec!["on", "--hsv", "120,100,0"],
        vec!["on", "--cold", "0", "--warm", "0"],
    ] {
        let output = against(&bulb, &addr, &args).await;
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        let stderr = String::from_utf8(output.stderr).expect("utf-8");
        assert!(
            stderr.contains("asks for no light at all"),
            "{args:?}: {stderr}"
        );
        assert!(bulb.requests().is_empty(), "{args:?} reached the bulb");
    }

    // One lit channel is enough, and the zeroes beside it are fine.
    let output = against(&bulb, &addr, &["on", "--rgb", "0,0,0", "--warm", "128"]).await;
    assert_eq!(output.status.code(), Some(0));
    let request = bulb.last_request().expect("a write arrived");
    assert_eq!(request["params"]["r"], 0);
    assert_eq!(request["params"]["w"], 128);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_white_emitter_conflicts_with_temp_and_scene_but_not_with_a_colour() {
    let bulb = MockBulb::start().await;
    let addr = bulb.addr().to_string();

    for pair in [
        vec!["--cold", "12", "--kelvin", "2700"],
        vec!["--warm", "34", "--scene", "Party"],
    ] {
        let mut args = vec!["on"];
        args.extend(pair.iter().copied());
        let output = against(&bulb, &addr, &args).await;
        assert_eq!(output.status.code(), Some(2), "{pair:?}");
        assert!(bulb.requests().is_empty(), "{pair:?} reached the bulb");
    }

    // And the two whites are not exclusive with each other.
    let output = against(&bulb, &addr, &["on", "--cold", "12", "--warm", "34"]).await;
    assert_eq!(output.status.code(), Some(0));
}

#[tokio::test(flavor = "multi_thread")]
async fn status_shows_a_white_emitter_only_when_it_is_lit() {
    // A bulb in channel mode reports `c` and `w` on every read, both `0`
    // unless something set them, so the human line would otherwise carry two
    // columns that almost never say anything.
    let bulb = MockBulb::builder()
        .pilot(serde_json::json!({
            "state": true, "r": 255, "g": 80, "b": 0, "c": 0, "w": 64,
            "dimming": 100, "sceneId": 0
        }))
        .start()
        .await;
    let addr = bulb.addr().to_string();

    let line = String::from_utf8(against(&bulb, &addr, &["status"]).await.stdout).expect("utf-8");
    assert_eq!(line.trim(), "on  rgb 255,80,0  warm 64  100%");

    // `--json` renders whatever the bulb reported, lit or not.
    let json = stdout_json(&against(&bulb, &addr, &["--json", "status"]).await);
    assert_eq!(json["result"]["c"], 0);
    assert_eq!(json["result"]["w"], 64);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_scene_is_named_or_numbered_and_matched_leniently() {
    let bulb = MockBulb::start().await;
    let addr = bulb.addr().to_string();

    for spelling in ["Deep dive", "deep-dive", "DEEPDIVE", "23"] {
        against(&bulb, &addr, &["on", "--scene", spelling]).await;
        let request = bulb.last_request().expect("a write arrived");
        assert_eq!(request["params"]["sceneId"], 23, "{spelling}");
    }

    // An id the bulb accepts and then does something else with is refused
    // before it is sent: 41 plays at a third of normal brightness.
    let output = against(&bulb, &addr, &["on", "--scene", "41"]).await;
    assert_eq!(
        output.status.code(),
        Some(2),
        "a bad value is a usage error"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn off_and_toggle_write_the_power_state() {
    let bulb = MockBulb::builder()
        .pilot(serde_json::json!({"state": true, "dimming": 100}))
        .start()
        .await;
    let addr = bulb.addr().to_string();

    let off = against(&bulb, &addr, &["off"]).await;
    assert_eq!(off.status.code(), Some(0));
    assert_snapshot!(String::from_utf8(off.stdout).unwrap().trim(), @"off");
    assert_eq!(
        bulb.last_request().expect("a write")["params"]["state"],
        Value::Bool(false)
    );

    let mut off_json = stdout_json(&against(&bulb, &addr, &["--json", "off"]).await);
    off_json["target"] = json!("<target>");
    assert_json_snapshot!(off_json, @r#"
    {
      "command": "off",
      "ok": true,
      "result": {
        "state": false
      },
      "target": "<target>"
    }
    "#);

    // The bulb is now off, so a toggle turns it back on.
    let output = against(&bulb, &addr, &["toggle"]).await;
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        bulb.last_request().expect("a write")["params"]["state"],
        Value::Bool(true)
    );
    assert_snapshot!(
        String::from_utf8(output.stdout).expect("utf-8").trim(),
        @"on"
    );

    let mut toggle_json = stdout_json(&against(&bulb, &addr, &["--json", "toggle"]).await);
    toggle_json["target"] = json!("<target>");
    assert_json_snapshot!(toggle_json, @r#"
    {
      "command": "toggle",
      "ok": true,
      "result": {
        "state": false
      },
      "target": "<target>"
    }
    "#);
}

#[tokio::test(flavor = "multi_thread")]
async fn write_commands_render_human_and_json_snapshots() {
    let bulb = MockBulb::start().await;
    let addr = bulb.addr().to_string();

    let on_rgbww = against(
        &bulb,
        &addr,
        &[
            "on", "--rgb", "255,80,0", "--cold", "0", "--warm", "64", "-b", "40",
        ],
    )
    .await;
    assert_snapshot!(
        String::from_utf8(on_rgbww.stdout).unwrap().trim(),
        @"on  rgb 255,80,0  cold 0  warm 64  40%"
    );

    let mut on_rgbww_json = stdout_json(
        &against(
            &bulb,
            &addr,
            &[
                "--json", "on", "--rgb", "255,80,0", "--cold", "0", "--warm", "64", "-b", "40",
            ],
        )
        .await,
    );
    on_rgbww_json["target"] = json!("<target>");
    assert_json_snapshot!(on_rgbww_json, @r#"
    {
      "command": "on",
      "ok": true,
      "result": {
        "c": 0,
        "dimming": 40,
        "rgb": [
          255,
          80,
          0
        ],
        "state": true,
        "w": 64
      },
      "target": "<target>"
    }
    "#);

    let on_scene = against(
        &bulb,
        &addr,
        &["on", "--scene", "Deep dive", "--speed", "150", "-b", "80"],
    )
    .await;
    assert_snapshot!(
        String::from_utf8(on_scene.stdout).unwrap().trim(),
        @"on  scene Deep dive (23)  speed 150  80%"
    );

    let mut on_scene_json = stdout_json(
        &against(
            &bulb,
            &addr,
            &[
                "--json",
                "on",
                "--scene",
                "Deep dive",
                "--speed",
                "150",
                "-b",
                "80",
            ],
        )
        .await,
    );
    on_scene_json["target"] = json!("<target>");
    assert_json_snapshot!(on_scene_json, @r#"
    {
      "command": "on",
      "ok": true,
      "result": {
        "dimming": 80,
        "scene": "Deep dive",
        "sceneId": 23,
        "speed": 150,
        "state": true
      },
      "target": "<target>"
    }
    "#);

    let set_kelvin = against(&bulb, &addr, &["set", "--kelvin", "2700", "-b", "60"]).await;
    assert_snapshot!(
        String::from_utf8(set_kelvin.stdout).unwrap().trim(),
        @"on  2700 K  60%"
    );

    let mut set_kelvin_json = stdout_json(
        &against(
            &bulb,
            &addr,
            &["--json", "set", "--kelvin", "2700", "-b", "60"],
        )
        .await,
    );
    set_kelvin_json["target"] = json!("<target>");
    assert_json_snapshot!(set_kelvin_json, @r#"
    {
      "command": "set",
      "ok": true,
      "result": {
        "dimming": 60,
        "state": true,
        "temp": 2700
      },
      "target": "<target>"
    }
    "#);

    let mut pulse_json = stdout_json(
        &against(
            &bulb,
            &addr,
            &["--json", "pulse", "--delta", "-80", "--duration", "150"],
        )
        .await,
    );
    pulse_json["target"] = json!("<target>");
    assert_json_snapshot!(pulse_json, @r#"
    {
      "command": "pulse",
      "ok": true,
      "result": {
        "delta": -80,
        "duration": 150
      },
      "target": "<target>"
    }
    "#);
}

#[tokio::test(flavor = "multi_thread")]
async fn set_uses_set_state_and_needs_something_to_set() {
    let bulb = MockBulb::start().await;
    let addr = bulb.addr().to_string();

    against(&bulb, &addr, &["set", "--kelvin", "2700"]).await;
    let request = bulb.last_request().expect("a write arrived");
    assert_eq!(request["method"], "setState");
    assert_eq!(request["params"]["temp"], 2700);

    // `on` is complete on its own and `set` is not, which no single clap group
    // can express — but it is still a usage error, and exits like one.
    let output = against(&bulb, &addr, &["set"]).await;
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8(output.stderr).expect("utf-8");
    assert!(stderr.contains("needs something to set"), "{stderr}");
    assert!(stderr.contains("Usage:"), "{stderr}");
}

#[tokio::test(flavor = "multi_thread")]
async fn two_ways_of_saying_a_colour_is_a_usage_error() {
    // clap rejects it before anything is sent. `PilotBuilder` refuses the same
    // pair, but only once the command is running and with no flag to name.
    let bulb = MockBulb::start().await;
    let addr = bulb.addr().to_string();

    for pair in [
        vec!["--rgb", "255,0,0", "--kelvin", "2700"],
        vec!["--rgb", "255,0,0", "--hsv", "0,100,100"],
        vec!["--scene", "Party", "--kelvin", "2700"],
    ] {
        let mut args = vec!["on"];
        args.extend(pair.iter().copied());
        let output = against(&bulb, &addr, &args).await;
        assert_eq!(output.status.code(), Some(2), "{pair:?}");
        assert!(bulb.requests().is_empty(), "{pair:?} reached the bulb");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn asking_a_bulb_for_what_it_has_no_hardware_for_names_its_class() {
    // The bulb will not refuse this itself — measured: it answers `success`
    // for parameters it has nothing to apply to.
    let bulb = MockBulb::builder()
        .personality(Personality::dimmable_white())
        .start()
        .await;
    let addr = bulb.addr().to_string();

    let output = against(&bulb, &addr, &["on", "--rgb", "255,0,0"]).await;
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8(output.stderr).expect("utf-8");
    assert!(stderr.contains("ESP06_SHDW9_01"), "{stderr}");
    assert!(stderr.contains("Dimmable White"), "{stderr}");
    assert!(stderr.contains("cannot show a colour"), "{stderr}");

    // And it was refused before any write went out.
    assert!(
        bulb.requests().iter().all(|raw| !raw.contains("setPilot")),
        "{:?}",
        bulb.requests()
    );

    // The white emitters are gated the same way and named separately, since
    // "cannot show a colour" is not what was asked for.
    let output = against(&bulb, &addr, &["on", "--warm", "64"]).await;
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8(output.stderr).expect("utf-8");
    assert!(
        stderr.contains("cannot be given raw white channels"),
        "{stderr}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_target_may_be_a_mac_in_any_spelling() {
    let bulb = MockBulb::builder().mac("9877d5230f0a").start().await;

    for spelling in ["9877d5230f0a", "98:77:d5:23:0f:0a", "9877D5230F0A"] {
        let output = against(&bulb, spelling, &["--json", "status"]).await;
        assert_eq!(output.status.code(), Some(0), "{spelling}");
        // The envelope echoes the argument as it was typed.
        assert_eq!(stdout_json(&output)["target"], spelling);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mac_nothing_answers_to_is_not_found_rather_than_a_failure() {
    let bulb = MockBulb::builder().mac("9877d5230f0a").start().await;

    let output = against(&bulb, "aabbccddeeff", &["status"]).await;
    assert_eq!(output.status.code(), Some(3), "not found has its own code");
    let stderr = String::from_utf8(output.stderr).expect("utf-8");
    assert!(stderr.contains("aabbccddeeff"), "{stderr}");
    assert!(stderr.contains("powered off"), "{stderr}");
}

#[test]
fn a_target_that_is_neither_an_address_nor_a_mac_is_a_usage_error() {
    let output = wizlight(&["status", "kitchen"]);
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8(output.stderr).expect("utf-8");
    assert!(
        stderr.contains("neither an IP address nor a MAC"),
        "{stderr}"
    );
}

#[test]
fn a_command_needs_a_target_or_all_and_not_both() {
    assert_eq!(wizlight(&["status"]).status.code(), Some(2));
    assert_eq!(
        wizlight(&["status", "--all", "9877d5230f0a"]).status.code(),
        Some(2)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn all_fans_out_and_one_failure_does_not_hide_the_others() {
    let working = MockBulb::builder()
        .mac("9877d5230f0a")
        .pilot(serde_json::json!({"state": true, "dimming": 100}))
        .start()
        .await;
    let deaf = MockBulb::builder().mac("9877d523a4da").start().await;
    let addrs = [working.addr().to_string(), deaf.addr().to_string()];

    let output = tokio::task::spawn_blocking(move || {
        wizlight(&[
            "--json",
            "--broadcast",
            &addrs[0],
            "--broadcast",
            &addrs[1],
            "--wait",
            SCAN,
            "--timeout",
            "0.05",
            "status",
            "--all",
        ])
    });
    // It answers the scan and then goes quiet, so it is found and then
    // unreachable — waited for rather than timed, because a cold debug binary
    // can take longer to start than any sleep worth writing.
    goes_quiet_once_scanned(&deaf).await;
    let output = output.await.expect("the command ran");

    assert_eq!(output.status.code(), Some(1), "a partial failure is not 0");
    let mut json = stdout_json(&output);
    let err = json["result"][1]["error"].as_str().expect("a message");
    assert!(err.contains("no reply"), "{err}");
    json["result"][1]["error"] = json!("<timeout>");
    assert_json_snapshot!(json, @r#"
    {
      "command": "status",
      "ok": false,
      "result": [
        {
          "ok": true,
          "result": {
            "dimming": 100,
            "state": true
          },
          "target": "9877d5230f0a"
        },
        {
          "error": "<timeout>",
          "ok": false,
          "target": "9877d523a4da"
        }
      ],
      "target": null
    }
    "#);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fan_out_labels_every_line_with_the_bulb_it_came_from() {
    let one = MockBulb::builder()
        .mac("9877d5230f0a")
        .pilot(serde_json::json!({"state": true, "dimming": 100}))
        .start()
        .await;
    let two = MockBulb::builder()
        .mac("9877d523a4da")
        .pilot(serde_json::json!({"state": false, "dimming": 40}))
        .start()
        .await;
    let addrs = [one.addr().to_string(), two.addr().to_string()];

    let output = tokio::task::spawn_blocking({
        let addrs = addrs.clone();
        move || {
            wizlight(&[
                "--broadcast",
                &addrs[0],
                "--broadcast",
                &addrs[1],
                "--wait",
                SCAN,
                "status",
                "--all",
            ])
        }
    })
    .await
    .expect("the command ran");

    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8(output.stdout).expect("utf-8");
    // One line per bulb, MAC first, so the output stays greppable.
    assert_snapshot!(
        stdout.trim(),
        @r"
    9877d5230f0a  on  100%
    9877d523a4da  off  40%
    "
    );

    // Multi-line reports (`info --all`) use a MAC heading and a two-space indent.
    let multi = tokio::task::spawn_blocking(move || {
        wizlight(&[
            "--broadcast",
            &addrs[0],
            "--broadcast",
            &addrs[1],
            "--wait",
            SCAN,
            "info",
            "--all",
        ])
    })
    .await
    .expect("the command ran");
    assert_eq!(multi.status.code(), Some(0));
    let stdout = String::from_utf8(multi.stdout).expect("utf-8");
    assert_snapshot!(
        stdout.trim(),
        @r"
    9877d5230f0a:
      model        ESP25_SHRGB_01
      firmware     1.38.0
      class        RGB Tunable (RGB)
      kelvin       2200-6500 K
      can          colour, tunable white, scenes, dimming
      scenes       39
      derived from ModuleName
    9877d523a4da:
      model        ESP25_SHRGB_01
      firmware     1.38.0
      class        RGB Tunable (RGB)
      kelvin       2200-6500 K
      can          colour, tunable white, scenes, dimming
      scenes       39
      derived from ModuleName
    "
    );
}

#[test]
fn no_subcommand_is_a_usage_error_not_a_success() {
    let output = wizlight(&[]);
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8(output.stderr).expect("utf-8");
    assert!(stderr.contains("Usage:"), "{stderr}");
}

#[test]
fn an_unknown_subcommand_is_a_usage_error() {
    let output = wizlight(&["nosuchcommand"]);
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn help_succeeds_and_is_printed_to_stdout() {
    for flag in ["--help", "-h"] {
        let output = wizlight(&[flag]);
        assert_eq!(output.status.code(), Some(0), "{flag}");
        let stdout = String::from_utf8(output.stdout).expect("utf-8");
        assert!(stdout.contains("Usage:"), "{flag}: {stdout}");
    }
}

#[test]
fn help_leaks_no_rustdoc_at_either_length() {
    // clap promotes the `Cli` doc comment to the long description unless
    // `long_about = None` says otherwise, which had `--help` opening with
    // "Global CLI flags shared across all commands." while `-h` did not.
    //
    // This asserted `long == short` while every flag's help was one line. It
    // no longer is — `--broadcast` needs a second paragraph to explain the
    // multi-homed case, and telling only `--help` about it is exactly what the
    // two lengths are for. So the invariant is what it always meant: the same
    // opening, and no internal notes in either.
    let long = String::from_utf8(wizlight(&["--help"]).stdout).expect("utf-8");
    let short = String::from_utf8(wizlight(&["-h"]).stdout).expect("utf-8");

    for help in [&long, &short] {
        assert!(help.starts_with("Control Philips WiZ bulbs"), "{help}");
        assert!(!help.contains("Global CLI flags"), "{help}");
        // Every visible subcommand is listed at both lengths.
        for command in [
            "discover", "status", "on", "off", "info", "set", "toggle", "pulse", "scenes", "watch",
            "bench",
        ] {
            assert!(help.contains(command), "{command} missing from {help}");
        }
        assert!(
            !help.contains("completions"),
            "hidden command leaked: {help}"
        );
    }

    // The long form is the one that elaborates, and only it.
    assert!(long.contains("multi-homed"), "{long}");
    assert!(long.contains("Start with:"), "{long}");
    assert!(
        long.lines().count() <= 80,
        "help is taller than a terminal: {long}"
    );
    let commands = long
        .split_once("Commands:")
        .and_then(|(_, rest)| rest.split_once("Options:"))
        .map(|(commands, _)| commands)
        .expect("commands section");
    for pair in [
        ("discover", "status"),
        ("status", "on"),
        ("on", "off"),
        ("off", "info"),
    ] {
        assert!(
            commands.find(&format!("  {}", pair.0)) < commands.find(&format!("  {}", pair.1)),
            "wrong command order: {commands}"
        );
    }
    assert!(short.len() < long.len(), "-h should be the summary");
}

#[test]
fn on_set_and_bench_long_help_include_working_examples() {
    for command in ["on", "set", "pulse", "bench"] {
        let output = wizlight(&[command, "--help"]);
        assert_eq!(output.status.code(), Some(0), "{command}");
        let help = String::from_utf8(output.stdout).expect("utf-8");
        assert!(help.contains("Examples:"), "{command}: {help}");
        assert!(
            help.contains(&format!("wizlight {command}")),
            "{command}: {help}"
        );
    }
}

#[test]
fn every_command_and_flag_has_help_text() {
    fn check(command: &clap::Command) {
        assert!(
            command.get_about().is_some(),
            "{} has no about",
            command.get_name()
        );
        for argument in command.get_arguments() {
            assert!(
                argument.get_help().is_some(),
                "{} {} has no help",
                command.get_name(),
                argument.get_id()
            );
        }
        for subcommand in command.get_subcommands() {
            check(subcommand);
        }
    }

    check(&Cli::command());
}

#[test]
fn completions_generate_for_every_supported_shell_with_scene_hints() {
    for scene in Scene::all() {
        let hint = scene.name().to_ascii_lowercase().replace(' ', "-");
        Cli::try_parse_from(["wizlight", "on", "192.168.0.5", "--scene", &hint])
            .unwrap_or_else(|error| panic!("completion `{hint}` does not parse: {error}"));
    }

    for shell in ["bash", "zsh", "fish", "powershell", "elvish"] {
        let output = wizlight(&["completions", shell]);
        assert_eq!(output.status.code(), Some(0), "{shell}");
        assert!(output.stderr.is_empty(), "{shell}: {:?}", output.stderr);
        let script = String::from_utf8(output.stdout).expect("utf-8");
        assert!(script.contains("wizlight"), "{shell}: {script}");
        if matches!(shell, "bash" | "zsh" | "fish") {
            assert!(
                script.contains("deep-dive"),
                "scene hints missing from {shell}"
            );
        }
    }
}

#[test]
fn version_reports_the_crate_version() {
    // Asserted against `CARGO_PKG_VERSION` rather than a literal, so the two
    // cannot drift apart on the next release.
    let expected = format!("wizlight {}", env!("CARGO_PKG_VERSION"));
    for flag in ["--version", "-V"] {
        let output = wizlight(&[flag]);
        assert_eq!(output.status.code(), Some(0), "{flag}");
        let stdout = String::from_utf8(output.stdout).expect("utf-8");
        assert_eq!(stdout.trim(), expected, "{flag}");
    }
}

#[test]
fn version_does_not_need_a_subcommand() {
    // `arg_required_else_help` must not turn `--version` into a usage error.
    assert_eq!(wizlight(&["--version"]).status.code(), Some(0));
}

#[test]
fn the_command_tree_is_internally_consistent() {
    // clap's own validation: duplicate short flags, conflicting names, bad arg
    // groups. Cheap insurance now that `-v` and `-V` sit next to each other.
    Cli::command().debug_assert();
}

#[test]
fn verbosity_controls_the_log_output() {
    let quiet = String::from_utf8(scan(&["discover"]).stderr).expect("utf-8");
    assert!(
        !quiet.contains("parsed invocation"),
        "logs at the default level: {quiet}"
    );

    let loud =
        String::from_utf8(scan(&["-vv", "--timeout", "9", "discover"]).stderr).expect("utf-8");
    assert!(loud.contains("parsed invocation"), "{loud}");
    assert!(loud.contains("timeout=9s"), "{loud}");
}

#[test]
fn rust_log_overrides_the_verbosity_flag() {
    let output = scan_with_env(&["discover"], "RUST_LOG", "debug");

    let stderr = String::from_utf8(output.stderr).expect("utf-8");
    assert!(stderr.contains("parsed invocation"), "{stderr}");
}

#[test]
fn logging_never_lands_on_stdout() {
    // Log output on stdout would corrupt `--json` for anything parsing it.
    let stdout = String::from_utf8(scan(&["-vvv", "--json", "discover"]).stdout).expect("utf-8");
    let value: Value = serde_json::from_str(stdout.trim()).expect("stdout is only the payload");
    assert_eq!(value["command"], "discover");
}

#[test]
fn output_is_not_coloured_when_it_is_not_going_to_a_terminal() {
    // The test harness captures through a pipe, so nothing here is a TTY.
    // `tracing-subscriber` colours by default and would otherwise write escape
    // sequences into whatever the output was redirected to.
    let stderr = String::from_utf8(scan(&["-vv", "discover"]).stderr).expect("utf-8");
    assert!(stderr.contains("parsed invocation"), "{stderr}");
    assert!(
        !stderr.contains('\x1b'),
        "ANSI escape in a pipe: {stderr:?}"
    );
}

#[test]
fn no_color_suppresses_colour() {
    let output = scan_with_env(&["-vv", "discover"], "NO_COLOR", "1");
    let stderr = String::from_utf8(output.stderr).expect("utf-8");
    assert!(!stderr.contains('\x1b'), "{stderr:?}");
}

#[test]
fn stream_and_expect_flags_parse_globally_and_reject_zero() {
    let cli =
        Cli::try_parse_from(["wizlight", "--stream", "--expect", "2", "discover"]).expect("parses");
    assert!(cli.stream);
    assert_eq!(cli.expect, Some(2));

    let after = Cli::try_parse_from(["wizlight", "on", "--all", "--stream", "--expect", "3"])
        .expect("global flags work after subcommand");
    assert!(after.stream);
    assert_eq!(after.expect, Some(3));

    assert!(Cli::try_parse_from(["wizlight", "--expect", "0", "discover"]).is_err());
    assert!(Cli::try_parse_from(["wizlight", "--expect", "-1", "discover"]).is_err());
    assert!(Cli::try_parse_from(["wizlight", "--expect", "two", "discover"]).is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn expect_stops_discover_and_fan_out_early_without_changing_output_shape() {
    let one = MockBulb::builder().mac("9877d523a4da").start().await;
    let two = MockBulb::builder().mac("9877d5230f0a").start().await;
    let addrs = [one.addr().to_string(), two.addr().to_string()];

    // A 4-second scan window that stops as soon as both expected bulbs answer.
    let started = Instant::now();
    let discover_out = tokio::task::spawn_blocking({
        let addrs = addrs.clone();
        move || {
            wizlight(&[
                "--json",
                "--broadcast",
                &addrs[0],
                "--broadcast",
                &addrs[1],
                "--wait",
                "4",
                "--expect",
                "2",
                "discover",
            ])
        }
    })
    .await
    .expect("discover ran");
    let discover_elapsed = started.elapsed();

    assert_eq!(discover_out.status.code(), Some(0));
    assert!(
        discover_elapsed < Duration::from_secs(2),
        "expected early stop well before 4s wait, took {discover_elapsed:?}"
    );
    let json = stdout_json(&discover_out);
    let macs: Vec<&str> = json["result"]
        .as_array()
        .expect("array")
        .iter()
        .map(|entry| entry["mac"].as_str().expect("mac"))
        .collect();
    // Buffered discover stays sorted by MAC.
    assert_eq!(macs, vec!["9877d5230f0a", "9877d523a4da"]);

    // Fan-out with --expect 2 also returns promptly with the buffered shape.
    let started = Instant::now();
    let fan_out = tokio::task::spawn_blocking(move || {
        wizlight(&[
            "--json",
            "--broadcast",
            &addrs[0],
            "--broadcast",
            &addrs[1],
            "--wait",
            "4",
            "--expect",
            "2",
            "on",
            "--all",
            "--rgb",
            "255,80,0",
        ])
    })
    .await
    .expect("fan-out ran");
    let fan_elapsed = started.elapsed();

    assert_eq!(fan_out.status.code(), Some(0));
    assert!(
        fan_elapsed < Duration::from_secs(2),
        "expected early fan-out stop well before 4s wait, took {fan_elapsed:?}"
    );
    let json = stdout_json(&fan_out);
    let targets: Vec<&str> = json["result"]
        .as_array()
        .expect("array")
        .iter()
        .map(|entry| entry["target"].as_str().expect("target"))
        .collect();
    assert_eq!(targets, vec!["9877d5230f0a", "9877d523a4da"]);
    assert_eq!(one.pilot()["r"], 255);
    assert_eq!(two.pilot()["r"], 255);
}

#[tokio::test(flavor = "multi_thread")]
async fn expect_falls_back_to_full_wait_when_fewer_bulbs_answer() {
    let bulb = MockBulb::builder().mac("9877d5230f0a").start().await;
    let addr = bulb.addr().to_string();

    let output = tokio::task::spawn_blocking(move || {
        wizlight(&[
            "--json",
            "--broadcast",
            &addr,
            "--wait",
            SCAN,
            "--expect",
            "3",
            "discover",
        ])
    })
    .await
    .expect("discover ran");

    assert_eq!(output.status.code(), Some(0));
    let json = stdout_json(&output);
    let items = json["result"].as_array().expect("array");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["mac"], "9877d5230f0a");
}

#[tokio::test(flavor = "multi_thread")]
async fn discover_stream_prints_fixed_width_rows_as_bulbs_answer() {
    let bulb = MockBulb::builder().mac("9877d5230f0a").start().await;
    let addr = bulb.addr().to_string();

    let (first_line, first_elapsed, status) = tokio::task::spawn_blocking(move || {
        let started = Instant::now();
        let mut child = Proc::new(env!("CARGO_BIN_EXE_wizlight"))
            .args([
                "--broadcast",
                &addr,
                "--wait",
                "2.5",
                "--stream",
                "discover",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawned wizlight");

        let mut reader = BufReader::new(child.stdout.take().expect("piped stdout"));
        let mut line = String::new();
        reader.read_line(&mut line).expect("read first line");
        let elapsed = started.elapsed();
        let status = child.wait().expect("child exited");
        (line, elapsed, status)
    })
    .await
    .expect("streamed discover ran");

    assert_eq!(status.code(), Some(0));
    assert!(
        first_elapsed < Duration::from_millis(1500),
        "first row should arrive before the 2.5s scan ends, took {first_elapsed:?}"
    );
    // Fixed-width MAC (12) and IPv4 (15), ragged model and firmware.
    assert_snapshot!(
        first_line.trim_end_matches(['\r', '\n']),
        @"9877d5230f0a  127.0.0.1        ESP25_SHRGB_01  1.38.0"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn discover_stream_empty_scan_succeeds_in_both_formats() {
    let human = tokio::task::spawn_blocking(|| scan(&["--stream", "discover"]))
        .await
        .expect("ran");
    assert_eq!(human.status.code(), Some(0));
    assert_snapshot!(
        String::from_utf8(human.stdout).expect("utf-8").trim(),
        @"no bulbs answered in 0.1s"
    );

    let json_out = tokio::task::spawn_blocking(|| scan(&["--stream", "--json", "discover"]))
        .await
        .expect("ran");
    assert_eq!(json_out.status.code(), Some(0));
    assert!(
        json_out.stdout.is_empty(),
        "empty NDJSON stream writes no lines"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn discover_ordering_is_arrival_under_stream_and_mac_sorted_when_buffered() {
    // `late` sorts first by MAC but answers after a delay; `fast` sorts second
    // by MAC and answers immediately.
    let late = MockBulb::builder().mac("9877d5230001").start().await;
    late.set_latency(Some(Duration::from_millis(250)));
    let fast = MockBulb::builder().mac("9877d523ffff").start().await;
    let addrs = [late.addr().to_string(), fast.addr().to_string()];

    // Buffered mode sorts by MAC regardless of arrival order.
    let buffered = tokio::task::spawn_blocking({
        let addrs = addrs.clone();
        move || {
            wizlight(&[
                "--json",
                "--broadcast",
                &addrs[0],
                "--broadcast",
                &addrs[1],
                "--wait",
                "1.0",
                "--expect",
                "2",
                "discover",
            ])
        }
    })
    .await
    .expect("buffered ran");
    assert_eq!(buffered.status.code(), Some(0));
    let buffered_macs: Vec<String> = stdout_json(&buffered)["result"]
        .as_array()
        .expect("array")
        .iter()
        .map(|item| item["mac"].as_str().expect("mac").to_owned())
        .collect();
    assert_eq!(buffered_macs, vec!["9877d5230001", "9877d523ffff"]);

    // Streaming mode emits NDJSON in arrival order (`fast` first, `late` second).
    let streamed = tokio::task::spawn_blocking(move || {
        wizlight(&[
            "--json",
            "--stream",
            "--broadcast",
            &addrs[0],
            "--broadcast",
            &addrs[1],
            "--wait",
            "1.0",
            "--expect",
            "2",
            "discover",
        ])
    })
    .await
    .expect("streamed ran");
    assert_eq!(streamed.status.code(), Some(0));
    let stdout = String::from_utf8(streamed.stdout).expect("utf-8");
    let lines: Vec<Value> = stdout
        .lines()
        .map(|line| serde_json::from_str(line).expect("NDJSON object"))
        .collect();
    assert_eq!(lines.len(), 2);
    for line in &lines {
        assert_eq!(line["ok"], true);
        assert_eq!(line["command"], "discover");
        assert!(line["target"].is_null());
    }
    let streamed_macs: Vec<&str> = lines
        .iter()
        .map(|line| line["result"]["mac"].as_str().expect("mac"))
        .collect();
    assert_eq!(streamed_macs, vec!["9877d523ffff", "9877d5230001"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn fan_out_stream_acts_immediately_and_emits_ndjson_with_partial_failures() {
    let bulb = MockBulb::builder()
        .mac("9877d5230f0a")
        .pilot(json!({"state": false, "dimming": 100}))
        .start()
        .await;
    let addr = bulb.addr().to_string();

    // Start a 2.5-second streaming fan-out and assert the bulb receives
    // `setPilot` long before the scan window ends.
    let started = Instant::now();
    let child_handle = tokio::task::spawn_blocking(move || {
        wizlight(&[
            "--broadcast",
            &addr,
            "--wait",
            "2.5",
            "--stream",
            "on",
            "--all",
            "--rgb",
            "255,80,0",
        ])
    });

    let mut acted_at = None;
    let deadline = Instant::now() + Duration::from_millis(1500);
    while Instant::now() < deadline {
        if bulb
            .requests()
            .iter()
            .any(|req| req.contains("\"setPilot\""))
        {
            acted_at = Some(started.elapsed());
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let acted_at = acted_at.expect("setPilot should arrive well before the 2.5s scan ends");
    assert!(
        acted_at < Duration::from_millis(1500),
        "expected immediate action, took {acted_at:?}"
    );
    let output = child_handle.await.expect("fan-out exited");
    assert_eq!(output.status.code(), Some(0));

    // Partial failure under `--stream --json`: `slow` answers discovery within
    // the 0.4s scan window (at 200ms) and then exceeds the 50ms request
    // timeout deterministically, so no polling race is possible even though
    // `--stream` dispatches immediately on arrival.
    let working = MockBulb::builder()
        .mac("9877d5230f0a")
        .pilot(json!({"state": true, "dimming": 100}))
        .start()
        .await;
    let slow = MockBulb::builder().mac("9877d523a4da").start().await;
    slow.set_latency(Some(Duration::from_millis(200)));
    let addrs = [working.addr().to_string(), slow.addr().to_string()];

    let output = tokio::task::spawn_blocking(move || {
        wizlight(&[
            "--json",
            "--stream",
            "--broadcast",
            &addrs[0],
            "--broadcast",
            &addrs[1],
            "--wait",
            SCAN,
            "--timeout",
            "0.05",
            "status",
            "--all",
        ])
    })
    .await
    .expect("streamed status ran");

    assert_eq!(output.status.code(), Some(1), "partial failure exits 1");
    let stdout = String::from_utf8(output.stdout).expect("utf-8");
    let by_target: BTreeMap<String, Value> = stdout
        .lines()
        .map(|line| {
            let value: Value = serde_json::from_str(line).expect("NDJSON line");
            let target = value["target"].as_str().expect("target").to_owned();
            (target, value)
        })
        .collect();
    assert_eq!(by_target.len(), 2);
    assert_eq!(by_target["9877d5230f0a"]["ok"], true);
    assert_eq!(by_target["9877d5230f0a"]["command"], "status");
    assert_eq!(by_target["9877d5230f0a"]["result"]["state"], true);
    assert_eq!(by_target["9877d523a4da"]["ok"], false);
    assert_eq!(by_target["9877d523a4da"]["command"], "status");
    assert!(
        by_target["9877d523a4da"]["error"]
            .as_str()
            .expect("error")
            .contains("no reply")
    );

    // Zero bulbs under `--stream --all` still exits 3 (not found).
    let none = tokio::task::spawn_blocking(|| scan(&["--stream", "status", "--all"]))
        .await
        .expect("ran");
    assert_eq!(none.status.code(), Some(3));
    assert!(none.stdout.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn stream_guards_against_acting_twice_when_a_bulb_changes_address_mid_scan() {
    // Two sockets with the same MAC simulate a bulb whose DHCP address changed
    // mid-scan: DiscoveryStream reports the MAC from both addresses, so the
    // CLI must act on it only once and count it once against `--expect`.
    let first = MockBulb::builder().mac("9877d5230f0a").start().await;
    let second = MockBulb::builder().mac("9877d5230f0a").start().await;
    let addrs = [first.addr().to_string(), second.addr().to_string()];

    let output = tokio::task::spawn_blocking({
        let addrs = addrs.clone();
        move || {
            wizlight(&[
                "--json",
                "--stream",
                "--broadcast",
                &addrs[0],
                "--broadcast",
                &addrs[1],
                "--wait",
                SCAN,
                "on",
                "--all",
                "--rgb",
                "255,0,0",
            ])
        }
    })
    .await
    .expect("streamed on ran");

    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8(output.stdout).expect("utf-8");
    assert_eq!(
        stdout.lines().count(),
        1,
        "one bulb reported once: {stdout}"
    );
    let set_pilots = first
        .requests()
        .iter()
        .chain(second.requests().iter())
        .filter(|req| req.contains("\"setPilot\""))
        .count();
    assert_eq!(set_pilots, 1, "must never send setPilot twice to one MAC");

    // Same MAC at two addresses must also emit one discover row and count as
    // one distinct bulb against `--expect 2`.
    let discover = tokio::task::spawn_blocking(move || {
        wizlight(&[
            "--json",
            "--stream",
            "--broadcast",
            &addrs[0],
            "--broadcast",
            &addrs[1],
            "--wait",
            SCAN,
            "--expect",
            "2",
            "discover",
        ])
    })
    .await
    .expect("streamed discover ran");

    assert_eq!(discover.status.code(), Some(0));
    let stdout = String::from_utf8(discover.stdout).expect("utf-8");
    assert_eq!(stdout.lines().count(), 1, "one discover row: {stdout}");
}
