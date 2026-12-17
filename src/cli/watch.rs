use std::collections::BTreeMap;
use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Context as _;
use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::{Cli, Target, target};
use crate::{Error, PUSH_PORT, Pilot, PushEvent, PushManager, PushSubscription, PushUnavailable};

const PILOT_FIELDS: &[&str] = &[
    "state", "r", "g", "b", "c", "w", "dimming", "temp", "sceneId", "effect", "speed", "ratio",
    "devices", "rssi", "src",
];

/// Debounce window covering a bulb's measured ~30 s / 5 s `firstBeat` boot burst.
const FIRST_BEAT_DEBOUNCE: Duration = Duration::from_secs(35);

enum WatchedEvent {
    SyncPilot {
        label: String,
        pilot: Pilot,
    },
    FirstBeat {
        label: String,
        addr: SocketAddr,
        mac: String,
    },
    WorkerStopped {
        label: String,
        error: Option<anyhow::Error>,
    },
}

struct WatchedEntry {
    addr: SocketAddr,
    last_first_beat: Option<Instant>,
    stop: watch::Sender<bool>,
    task: JoinHandle<anyhow::Result<()>>,
}

pub(super) async fn run(cli: &Cli, selection: &Target) -> anyhow::Result<()> {
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), PUSH_PORT);
    let manager = bind(addr).await?;
    let mut stdout = io::stdout().lock();
    run_with(
        cli,
        selection,
        manager,
        &mut stdout,
        tokio::signal::ctrl_c(),
    )
    .await
}

async fn bind(addr: SocketAddr) -> anyhow::Result<PushManager> {
    PushManager::bind_to(addr)
        .await
        .with_context(|| format!("cannot watch: UDP push listener {addr} is unavailable"))
}

async fn run_with<W, F>(
    cli: &Cli,
    selection: &Target,
    manager: PushManager,
    writer: &mut W,
    shutdown: F,
) -> anyhow::Result<()>
where
    W: io::Write,
    F: Future<Output = io::Result<()>>,
{
    run_with_debounce(
        cli,
        selection,
        manager,
        writer,
        shutdown,
        FIRST_BEAT_DEBOUNCE,
    )
    .await
}

async fn run_with_debounce<W, F>(
    cli: &Cli,
    selection: &Target,
    mut manager: PushManager,
    writer: &mut W,
    shutdown: F,
    first_beat_debounce: Duration,
) -> anyhow::Result<()>
where
    W: io::Write,
    F: Future<Output = io::Result<()>>,
{
    let listen_addr = manager.local_addr();
    let bulbs = resolve(cli, selection).await?;
    let subscriptions = subscribe(cli, &manager, bulbs).await?;
    let all = selection.all;
    let (event_tx, mut event_rx) = mpsc::unbounded_channel();
    let mut entries = BTreeMap::new();

    for (label, addr, subscription) in subscriptions {
        let entry = spawn_entry(label.clone(), addr, subscription, event_tx.clone());
        entries.insert(label, entry);
    }

    tokio::pin!(shutdown);
    let mut previous = BTreeMap::new();
    let failure = loop {
        tokio::select! {
            signal = &mut shutdown => {
                break signal.err().map(|error| anyhow::anyhow!(error).context("could not listen for Ctrl-C"));
            }
            event = event_rx.recv() => {
                let Some(event) = event else {
                    break Some(anyhow::anyhow!("the push listener stopped"));
                };
                match event {
                    WatchedEvent::SyncPilot { label, pilot } => {
                        let handled = (|| -> anyhow::Result<()> {
                            let timestamp = timestamp()?;
                            let line = if cli.json {
                                json_line(cli, all, &label, &timestamp, &pilot)?
                            } else {
                                human_line(all, &label, &timestamp, previous.get(&label), &pilot)?
                            };
                            writeln!(writer, "{line}")?;
                            writer.flush()?;
                            Ok(())
                        })();
                        if let Err(error) = handled {
                            break Some(error);
                        }
                        previous.insert(label, pilot);
                    }
                    WatchedEvent::FirstBeat { label, addr, mac } => {
                        let now = Instant::now();
                        let Some(entry) = entries.get(&label) else {
                            continue;
                        };
                        // Real hardware sends `firstBeat` from an ephemeral source
                        // port rather than 38899, so pair the observed IP with the
                        // bulb's control port.
                        let control_addr = SocketAddr::new(addr.ip(), entry.addr.port());
                        let ip_changed = control_addr != entry.addr;
                        let within_debounce = entry
                            .last_first_beat
                            .is_some_and(|prev| now.saturating_duration_since(prev) < first_beat_debounce);

                        if within_debounce && !ip_changed {
                            continue;
                        }

                        let previous_ip = ip_changed.then_some(entry.addr.ip());

                        if ip_changed {
                            let Some(old_entry) = entries.remove(&label) else {
                                continue;
                            };
                            stop_entry(&label, old_entry).await;
                            let subscription = match subscribe_or_rebind(
                                &mut manager,
                                listen_addr,
                                &mac,
                                control_addr,
                            )
                            .await
                            {
                                Ok(subscription) => subscription,
                                Err(error) => break Some(error),
                            };
                            let mut new_entry = spawn_entry(
                                label.clone(),
                                control_addr,
                                subscription,
                                event_tx.clone(),
                            );
                            new_entry.last_first_beat = Some(now);
                            entries.insert(label.clone(), new_entry);
                        } else {
                            if let Some(entry) = entries.get_mut(&label) {
                                entry.last_first_beat = Some(now);
                            }
                            if let Err(error) = manager.refresh().await {
                                tracing::warn!(%label, %error, "could not refresh push registration after firstBeat");
                            }
                        }

                        previous.remove(&label);

                        let handled = (|| -> anyhow::Result<()> {
                            let timestamp = timestamp()?;
                            let line = if cli.json {
                                first_beat_json_line(
                                    cli,
                                    all,
                                    &label,
                                    &mac,
                                    &timestamp,
                                    control_addr.ip(),
                                    previous_ip,
                                )?
                            } else {
                                first_beat_human_line(
                                    all,
                                    &label,
                                    &timestamp,
                                    control_addr.ip(),
                                    previous_ip,
                                )
                            };
                            writeln!(writer, "{line}")?;
                            writer.flush()?;
                            Ok(())
                        })();
                        if let Err(error) = handled {
                            break Some(error);
                        }
                    }
                    WatchedEvent::WorkerStopped { label, error } => {
                        if entries.contains_key(&label) {
                            break Some(error.unwrap_or_else(|| {
                                anyhow::anyhow!("push subscription for {label} stopped")
                            }));
                        }
                    }
                }
            }
        }
    };

    for (label, entry) in entries {
        stop_entry(&label, entry).await;
    }

    failure.map_or(Ok(()), Err)
}

fn spawn_entry(
    label: String,
    addr: SocketAddr,
    subscription: PushSubscription,
    events: mpsc::UnboundedSender<WatchedEvent>,
) -> WatchedEntry {
    let (stop, stop_rx) = watch::channel(false);
    let task = tokio::spawn(forward(label, subscription, events, stop_rx));
    WatchedEntry {
        addr,
        last_first_beat: None,
        stop,
        task,
    }
}

async fn stop_entry(label: &str, entry: WatchedEntry) {
    let _ = entry.stop.send(true);
    match entry.task.await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            tracing::warn!(%label, %error, "push subscription stopped during cleanup");
        }
        Err(error) => {
            tracing::warn!(%label, %error, "push subscription task failed during cleanup");
        }
    }
}

async fn subscribe_or_rebind(
    manager: &mut PushManager,
    listen_addr: SocketAddr,
    mac: &str,
    target: SocketAddr,
) -> anyhow::Result<PushSubscription> {
    match manager.subscribe(mac, target).await {
        Ok(subscription) => Ok(subscription),
        Err(Error::PushUnavailable(PushUnavailable::ListenerStopped)) => {
            *manager = bind(listen_addr).await?;
            manager
                .subscribe(mac, target)
                .await
                .with_context(|| format!("could not re-subscribe {mac} at {target}"))
        }
        Err(error) => Err(error.into()),
    }
}

async fn resolve(cli: &Cli, selection: &Target) -> anyhow::Result<Vec<target::Resolved>> {
    if let Some(spec) = &selection.target {
        let bulb = match spec.address() {
            Some(addr) => target::Resolved { addr, mac: None },
            None => {
                let discovery = cli.discovery(false)?;
                target::resolve(spec, &discovery, cli.wait).await?
            }
        };
        return Ok(vec![bulb]);
    }

    let discovery = cli.discovery(false)?;
    target::resolve_all(&discovery, cli.wait, cli.expect).await
}

async fn subscribe(
    cli: &Cli,
    manager: &PushManager,
    bulbs: Vec<target::Resolved>,
) -> anyhow::Result<Vec<(String, SocketAddr, PushSubscription)>> {
    let mut subscriptions = Vec::with_capacity(bulbs.len());
    for bulb in bulbs {
        let mac = match bulb.mac {
            Some(mac) => mac,
            None => bulb
                .connect(&cli.policy())
                .await?
                .get_pilot()
                .await?
                .mac
                .with_context(|| {
                    format!(
                        "{} did not report a MAC, so it cannot be watched",
                        bulb.addr
                    )
                })?,
        };
        match manager.subscribe(&mac, bulb.addr).await {
            Ok(subscription) => subscriptions.push((mac, bulb.addr, subscription)),
            Err(error) => {
                cancel(subscriptions).await;
                return Err(error.into());
            }
        }
    }
    Ok(subscriptions)
}

async fn cancel(subscriptions: Vec<(String, SocketAddr, PushSubscription)>) {
    for (mac, _addr, subscription) in subscriptions {
        if let Err(error) = subscription.cancel().await {
            tracing::warn!(%mac, %error, "could not unregister push subscription");
        }
    }
}

async fn forward(
    label: String,
    mut subscription: PushSubscription,
    events: mpsc::UnboundedSender<WatchedEvent>,
    mut stop: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let mut unexpected_error = None;
    loop {
        tokio::select! {
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow() {
                    break;
                }
            }
            event = subscription.recv() => match event {
                Some(PushEvent::SyncPilot { pilot, .. }) => {
                    if events.send(WatchedEvent::SyncPilot {
                        label: label.clone(),
                        pilot,
                    }).is_err() {
                        break;
                    }
                }
                Some(PushEvent::FirstBeat { addr, mac }) => {
                    if events.send(WatchedEvent::FirstBeat {
                        label: label.clone(),
                        addr,
                        mac,
                    }).is_err() {
                        break;
                    }
                }
                None => {
                    unexpected_error = Some(anyhow::anyhow!("push subscription for {label} stopped"));
                    break;
                }
            }
        }
    }

    if let Err(error) = subscription.cancel().await {
        tracing::warn!(%label, %error, "could not unregister push subscription");
    }
    if let Some(error) = unexpected_error {
        let _ = events.send(WatchedEvent::WorkerStopped {
            label,
            error: Some(error),
        });
    }
    Ok(())
}

fn timestamp() -> anyhow::Result<String> {
    timestamp_at(SystemTime::now())
}

fn timestamp_at(now: SystemTime) -> anyhow::Result<String> {
    let elapsed = now
        .duration_since(UNIX_EPOCH)
        .context("the system clock is before the Unix epoch")?;
    let seconds = elapsed.as_secs();
    let days = (seconds / 86_400) as i64;
    let seconds_of_day = seconds % 86_400;
    let (year, month, day) = civil_date(days);
    let hour = seconds_of_day / 3_600;
    let minute = seconds_of_day % 3_600 / 60;
    let second = seconds_of_day % 60;
    Ok(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{:03}Z",
        elapsed.subsec_millis()
    ))
}

fn civil_date(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    (year, month, day)
}

fn json_line(
    cli: &Cli,
    all: bool,
    label: &str,
    timestamp: &str,
    pilot: &Pilot,
) -> anyhow::Result<String> {
    let mut result = pilot_map(pilot)?;
    result.insert("timestamp".into(), json!(timestamp));
    if all {
        result.insert("target".into(), json!(label));
    }
    serde_json::to_string(&json!({
        "ok": true,
        "command": "watch",
        "target": cli.command.target(),
        "result": result,
    }))
    .context("could not render a push update")
}

fn first_beat_json_line(
    cli: &Cli,
    all: bool,
    label: &str,
    mac: &str,
    timestamp: &str,
    ip: IpAddr,
    previous_ip: Option<IpAddr>,
) -> anyhow::Result<String> {
    let mut result = Map::new();
    result.insert("event".into(), json!("firstBeat"));
    result.insert("mac".into(), json!(mac));
    result.insert("ip".into(), json!(ip.to_string()));
    if let Some(prev) = previous_ip {
        result.insert("previous_ip".into(), json!(prev.to_string()));
    }
    result.insert("timestamp".into(), json!(timestamp));
    if all {
        result.insert("target".into(), json!(label));
    }
    serde_json::to_string(&json!({
        "ok": true,
        "command": "watch",
        "target": cli.command.target(),
        "result": result,
    }))
    .context("could not render a firstBeat event")
}

fn human_line(
    all: bool,
    label: &str,
    timestamp: &str,
    previous: Option<&Pilot>,
    pilot: &Pilot,
) -> anyhow::Result<String> {
    let current = pilot_map(pilot)?;
    let previous = previous.map(pilot_map).transpose()?;
    let changed: Vec<String> = PILOT_FIELDS
        .iter()
        .filter_map(|field| {
            let value = current.get(*field);
            let old = previous.as_ref().and_then(|pilot| pilot.get(*field));
            (previous.is_none() || value != old).then(|| human_field(field, value))
        })
        .collect();
    let mut parts = vec![timestamp.to_owned()];
    if all {
        parts.push(label.to_owned());
    }
    parts.push(if changed.is_empty() {
        "no changes".to_owned()
    } else {
        changed.join("  ")
    });
    Ok(parts.join("  "))
}

fn first_beat_human_line(
    all: bool,
    label: &str,
    timestamp: &str,
    ip: IpAddr,
    previous_ip: Option<IpAddr>,
) -> String {
    let mut parts = vec![timestamp.to_owned()];
    if all {
        parts.push(label.to_owned());
    }
    parts.push("event=firstBeat".to_owned());
    parts.push(format!("ip={ip}"));
    if let Some(prev) = previous_ip {
        parts.push(format!("previous_ip={prev}"));
    }
    parts.join("  ")
}

fn pilot_map(pilot: &Pilot) -> anyhow::Result<Map<String, Value>> {
    serde_json::to_value(pilot)
        .context("could not render a push update")?
        .as_object()
        .cloned()
        .context("a pilot update was not an object")
}

fn human_field(field: &str, value: Option<&Value>) -> String {
    let rendered = match value {
        Some(Value::Bool(value)) if field == "state" => {
            if *value { "on" } else { "off" }.to_owned()
        }
        Some(Value::String(value)) => value.clone(),
        Some(value) => value.to_string(),
        None => "-".to_owned(),
    };
    format!("{field}={rendered}")
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crate::Bulb;
    use crate::mock::MockBulb;
    use clap::Parser as _;
    use tokio::net::UdpSocket;

    use super::*;

    fn loopback(port: u16) -> SocketAddr {
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)
    }

    fn selection(cli: &Cli) -> &Target {
        let super::super::Command::Watch(target) = &cli.command else {
            panic!("watch command")
        };
        target
    }

    async fn wait_for_registration(bulb: &MockBulb) {
        for _ in 0..100 {
            if bulb.push_target().is_some() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("watch did not register: {:?}", bulb.requests());
    }

    async fn wait_for_unregistration(bulb: &MockBulb) {
        for _ in 0..100 {
            if bulb
                .last_request()
                .is_some_and(|request| request["params"]["register"] == false)
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("watch did not unregister: {:?}", bulb.requests());
    }

    fn count_register_true(bulb: &MockBulb) -> usize {
        bulb.requests()
            .iter()
            .filter_map(|raw| serde_json::from_str::<Value>(raw).ok())
            .filter(|req| {
                req["method"] == "registration" && req["params"]["register"] == Value::Bool(true)
            })
            .count()
    }

    #[tokio::test]
    async fn mock_pushes_stream_as_ndjson_until_shutdown_unregisters() {
        let manager = PushManager::bind_to(loopback(0)).await.expect("bind push");
        let listen_addr = manager.local_addr();
        let bulb = MockBulb::builder()
            .push_port(listen_addr.port())
            .start()
            .await;
        let addr = bulb.addr().to_string();
        let cli = Cli::try_parse_from(["wizlight", "--json", "watch", &addr]).expect("parse");
        let shutdown = async {
            wait_for_registration(&bulb).await;
            let handle = Bulb::connect_to(bulb.addr()).await.expect("connect");
            handle
                .set_pilot(&crate::PilotBuilder::new().dimming(crate::Dimming::new(40).unwrap()))
                .await
                .expect("change state");
            tokio::time::sleep(Duration::from_millis(50)).await;
            Ok(())
        };
        let mut output = Vec::new();

        run_with(&cli, selection(&cli), manager, &mut output, shutdown)
            .await
            .expect("watch succeeds");

        let output = String::from_utf8(output).expect("utf-8");
        let lines: Vec<Value> = output
            .lines()
            .map(|line| serde_json::from_str(line).expect("one JSON object per line"))
            .collect();
        assert!(lines.len() >= 2, "{output}");
        assert!(lines.iter().all(|line| line["command"] == "watch"));
        assert!(lines.iter().all(|line| line["target"] == addr));
        assert!(lines.iter().any(|line| line["result"]["dimming"] == 40));
        assert!(
            lines
                .iter()
                .all(|line| line["result"]["timestamp"].is_string())
        );
        wait_for_unregistration(&bulb).await;
        assert_eq!(
            bulb.last_request().expect("unregistration")["params"]["register"],
            false
        );
        UdpSocket::bind(listen_addr)
            .await
            .expect("listener released after clean shutdown");
    }

    #[tokio::test]
    async fn human_mode_prints_only_fields_changed_after_the_first_update() {
        let manager = PushManager::bind_to(loopback(0)).await.expect("bind push");
        let bulb = MockBulb::builder()
            .push_port(manager.local_addr().port())
            .start()
            .await;
        let addr = bulb.addr().to_string();
        let cli = Cli::try_parse_from(["wizlight", "watch", &addr]).expect("parse");
        let shutdown = async {
            wait_for_registration(&bulb).await;
            let handle = Bulb::connect_to(bulb.addr()).await.expect("connect");
            handle
                .set_pilot(&crate::PilotBuilder::new().dimming(crate::Dimming::new(40).unwrap()))
                .await
                .expect("change state");
            tokio::time::sleep(Duration::from_millis(50)).await;
            Ok(())
        };
        let mut output = Vec::new();

        run_with(&cli, selection(&cli), manager, &mut output, shutdown)
            .await
            .expect("watch succeeds");

        let output = String::from_utf8(output).expect("utf-8");
        let changed = output
            .lines()
            .find(|line| line.contains("dimming=40"))
            .unwrap_or_else(|| panic!("changed update missing: {output}"));
        assert!(changed.contains("src=udp"), "{changed}");
        assert!(!changed.contains("state="), "{changed}");
        assert!(!changed.contains("temp="), "{changed}");
    }

    #[tokio::test]
    async fn all_tags_each_human_update_with_its_mac() {
        let manager = PushManager::bind_to(loopback(0)).await.expect("bind push");
        let port = manager.local_addr().port();
        let first = MockBulb::builder()
            .mac("9877d5230f0a")
            .push_port(port)
            .start()
            .await;
        let second = MockBulb::builder()
            .mac("9877d523a4da")
            .push_port(port)
            .start()
            .await;
        let first_addr = first.addr().to_string();
        let second_addr = second.addr().to_string();
        let cli = Cli::try_parse_from([
            "wizlight",
            "--broadcast",
            &first_addr,
            "--broadcast",
            &second_addr,
            "--wait",
            "0.1",
            "watch",
            "--all",
        ])
        .expect("parse");
        let mut output = Vec::new();

        run_with(&cli, selection(&cli), manager, &mut output, async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            Ok(())
        })
        .await
        .expect("watch succeeds");

        let output = String::from_utf8(output).expect("utf-8");
        assert!(
            output.lines().any(|line| line.contains(first.mac())),
            "{output}"
        );
        assert!(
            output.lines().any(|line| line.contains(second.mac())),
            "{output}"
        );
    }

    #[tokio::test]
    async fn first_beat_is_logged_debounced_and_refreshes_registration_immediately() {
        let manager = PushManager::bind_to(loopback(0)).await.expect("bind push");
        let listen_addr = manager.local_addr();
        let bulb = MockBulb::builder()
            .mac("9877d5230f0a")
            .push_port(listen_addr.port())
            .start()
            .await;
        let addr = bulb.addr().to_string();
        let cli = Cli::try_parse_from(["wizlight", "--json", "watch", &addr]).expect("parse");

        let shutdown = async {
            wait_for_registration(&bulb).await;
            let initial_regs = count_register_true(&bulb);

            // Simulate a reboot losing the bulb's registration via register: false.
            let sender = UdpSocket::bind(loopback(0)).await.expect("ephemeral sock");
            assert_ne!(sender.local_addr().unwrap().port(), bulb.port());
            let unregister = json!({
                "method": "registration",
                "params": {
                    "phoneMac": "AAAAAAAAAAAA",
                    "register": false,
                    "phoneIp": "127.0.0.1",
                    "id": "1"
                }
            })
            .to_string();
            sender
                .send_to(unregister.as_bytes(), bulb.addr())
                .await
                .expect("clear push registration");
            for _ in 0..50 {
                if bulb.push_target().is_none() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert!(
                bulb.push_target().is_none(),
                "registration should be cleared"
            );

            // Fire a burst of three `firstBeat` datagrams from an ephemeral port.
            let first_beat = json!({
                "method": "firstBeat",
                "env": "pro",
                "params": {
                    "mac": bulb.mac(),
                    "homeId": 19328771,
                    "fwVersion": "1.38.0",
                    "matterVersion": "v1.0",
                    "productId": 8871
                }
            })
            .to_string();
            for _ in 0..3 {
                sender
                    .send_to(first_beat.as_bytes(), listen_addr)
                    .await
                    .expect("send firstBeat");
            }

            // Watch must re-register immediately (without waiting for the 20 s keepalive).
            wait_for_registration(&bulb).await;
            assert!(
                count_register_true(&bulb) > initial_regs,
                "expected immediate push refresh after firstBeat"
            );

            // Confirm syncPilot resumes immediately after refresh.
            let handle = Bulb::connect_to(bulb.addr()).await.expect("connect");
            handle
                .set_pilot(&crate::PilotBuilder::new().dimming(crate::Dimming::new(33).unwrap()))
                .await
                .expect("change state after reboot");
            tokio::time::sleep(Duration::from_millis(50)).await;

            // After the debounce window expires, a new reboot burst is logged again.
            tokio::time::sleep(Duration::from_millis(150)).await;
            sender
                .send_to(first_beat.as_bytes(), listen_addr)
                .await
                .expect("send post-debounce firstBeat");
            tokio::time::sleep(Duration::from_millis(50)).await;
            Ok(())
        };

        let mut output = Vec::new();
        run_with_debounce(
            &cli,
            selection(&cli),
            manager,
            &mut output,
            shutdown,
            Duration::from_millis(120),
        )
        .await
        .expect("watch succeeds");

        let output = String::from_utf8(output).expect("utf-8");
        let lines: Vec<Value> = output
            .lines()
            .map(|line| serde_json::from_str(line).expect("ndjson"))
            .collect();
        let first_beats: Vec<&Value> = lines
            .iter()
            .filter(|line| line["result"]["event"] == "firstBeat")
            .collect();
        assert_eq!(
            first_beats.len(),
            2,
            "3-packet burst must debounce to 1 event, plus 1 after window: {output}"
        );
        assert_eq!(first_beats[0]["result"]["mac"], bulb.mac());
        assert_eq!(first_beats[0]["result"]["ip"], "127.0.0.1");
        assert!(
            lines.iter().any(|line| line["result"]["dimming"] == 33),
            "syncPilot should resume immediately after firstBeat refresh: {output}"
        );
    }

    #[tokio::test]
    async fn subscribe_or_rebind_recovers_after_cancelling_sole_subscription() {
        let mut manager = PushManager::bind_to(loopback(0)).await.expect("bind push");
        let listen_addr = manager.local_addr();
        let first_bulb = MockBulb::builder()
            .mac("9877d5230f0a")
            .push_port(listen_addr.port())
            .start()
            .await;
        let moved_bulb = MockBulb::builder()
            .mac("9877d5230f0a")
            .push_port(listen_addr.port())
            .start()
            .await;

        let sub = manager
            .subscribe(first_bulb.mac(), first_bulb.addr())
            .await
            .expect("initial subscribe");
        wait_for_registration(&first_bulb).await;

        // Dropping/cancelling the only subscription stops PushManager's listener;
        // subscribe_or_rebind must transparently re-bind the same port and subscribe
        // the bulb's new address.
        sub.cancel().await.expect("cancel initial subscription");

        let mut moved_sub = subscribe_or_rebind(
            &mut manager,
            listen_addr,
            moved_bulb.mac(),
            moved_bulb.addr(),
        )
        .await
        .expect("rebind and resubscribe");
        wait_for_registration(&moved_bulb).await;

        let handle = Bulb::connect_to(moved_bulb.addr()).await.expect("connect");
        handle
            .set_pilot(&crate::PilotBuilder::new().dimming(crate::Dimming::new(77).unwrap()))
            .await
            .expect("set state on moved bulb");

        let mut saw_update = false;
        for _ in 0..5 {
            if let Ok(Some(PushEvent::SyncPilot { pilot, .. })) =
                tokio::time::timeout(Duration::from_millis(200), moved_sub.recv()).await
            {
                if pilot.dimming == Some(77) {
                    saw_update = true;
                    break;
                }
            }
        }
        assert!(saw_update, "expected syncPilot from re-subscribed bulb");
        moved_sub.cancel().await.expect("cleanup");
    }

    #[test]
    fn timestamps_are_utc_rfc3339_across_a_leap_day() {
        assert_eq!(
            timestamp_at(UNIX_EPOCH).expect("epoch formats"),
            "1970-01-01T00:00:00.000Z"
        );
        assert_eq!(
            timestamp_at(UNIX_EPOCH + Duration::from_millis(951_782_400_123))
                .expect("leap day formats"),
            "2000-02-29T00:00:00.123Z"
        );
    }

    #[test]
    fn all_json_tags_each_update_inside_the_result() {
        let cli = Cli::try_parse_from(["wizlight", "--json", "watch", "--all"]).expect("parse");
        let pilot = Pilot {
            mac: Some("9877d5230f0a".to_owned()),
            state: Some(true),
            ..Pilot::default()
        };
        let line =
            json_line(&cli, true, "9877d5230f0a", "2026-09-14T12:00:00Z", &pilot).expect("render");
        let value: Value = serde_json::from_str(&line).expect("JSON");

        insta::assert_json_snapshot!(value, @r#"
        {
          "command": "watch",
          "ok": true,
          "result": {
            "mac": "9877d5230f0a",
            "state": true,
            "target": "9877d5230f0a",
            "timestamp": "2026-09-14T12:00:00Z"
          },
          "target": null
        }
        "#);
    }

    #[test]
    fn first_beat_human_and_json_renderings_match_snapshots() {
        let ip = IpAddr::V4(Ipv4Addr::new(192, 168, 0, 6));
        let prev = IpAddr::V4(Ipv4Addr::new(192, 168, 0, 5));

        let single =
            first_beat_human_line(false, "9877d5230f0a", "2026-12-17T10:57:25.508Z", ip, None);
        let moved = first_beat_human_line(
            false,
            "9877d5230f0a",
            "2026-12-17T10:57:25.508Z",
            ip,
            Some(prev),
        );
        let all = first_beat_human_line(true, "9877d5230f0a", "2026-12-17T10:57:25.508Z", ip, None);

        insta::assert_snapshot!(
            [single, moved, all].join("\n"),
            @r"
        2026-12-17T10:57:25.508Z  event=firstBeat  ip=192.168.0.6
        2026-12-17T10:57:25.508Z  event=firstBeat  ip=192.168.0.6  previous_ip=192.168.0.5
        2026-12-17T10:57:25.508Z  9877d5230f0a  event=firstBeat  ip=192.168.0.6
        "
        );

        let cli = Cli::try_parse_from(["wizlight", "--json", "watch", "9877d5230f0a"]).unwrap();
        let json_moved: Value = serde_json::from_str(
            &first_beat_json_line(
                &cli,
                false,
                "9877d5230f0a",
                "9877d5230f0a",
                "2026-12-17T10:57:25.508Z",
                ip,
                Some(prev),
            )
            .unwrap(),
        )
        .unwrap();
        insta::assert_json_snapshot!(json_moved, @r#"
        {
          "command": "watch",
          "ok": true,
          "result": {
            "event": "firstBeat",
            "ip": "192.168.0.6",
            "mac": "9877d5230f0a",
            "previous_ip": "192.168.0.5",
            "timestamp": "2026-12-17T10:57:25.508Z"
          },
          "target": "9877d5230f0a"
        }
        "#);
    }

    #[test]
    fn watch_human_and_json_renderings_match_snapshots() {
        let first = serde_json::from_value::<Pilot>(json!({
            "mac": "9877d5230f0a",
            "rssi": -55,
            "src": "wizc1",
            "state": true,
            "sceneId": 11,
            "temp": 2700,
            "dimming": 100
        }))
        .expect("pilot");
        let second = serde_json::from_value::<Pilot>(json!({
            "mac": "9877d5230f0a",
            "rssi": -56,
            "src": "udp",
            "state": true,
            "sceneId": 0,
            "r": 255,
            "g": 80,
            "b": 0,
            "c": 0,
            "w": 0,
            "dimming": 40
        }))
        .expect("pilot");

        let line1 = human_line(
            false,
            "9877d5230f0a",
            "2026-11-10T12:00:00.000Z",
            None,
            &first,
        )
        .unwrap();
        let line2 = human_line(
            false,
            "9877d5230f0a",
            "2026-11-10T12:00:00.450Z",
            Some(&first),
            &second,
        )
        .unwrap();
        let line3 = human_line(
            false,
            "9877d5230f0a",
            "2026-11-10T12:00:01.000Z",
            Some(&second),
            &second,
        )
        .unwrap();
        let line_all = human_line(
            true,
            "9877d5230f0a",
            "2026-11-10T12:00:01.500Z",
            Some(&first),
            &second,
        )
        .unwrap();

        insta::assert_snapshot!(
            [line1, line2, line3, line_all].join("\n"),
            @r"
        2026-11-10T12:00:00.000Z  state=on  r=-  g=-  b=-  c=-  w=-  dimming=100  temp=2700  sceneId=11  effect=-  speed=-  ratio=-  devices=-  rssi=-55  src=wizc1
        2026-11-10T12:00:00.450Z  r=255  g=80  b=0  c=0  w=0  dimming=40  temp=-  sceneId=0  rssi=-56  src=udp
        2026-11-10T12:00:01.000Z  no changes
        2026-11-10T12:00:01.500Z  9877d5230f0a  r=255  g=80  b=0  c=0  w=0  dimming=40  temp=-  sceneId=0  rssi=-56  src=udp
        "
        );

        let cli = Cli::try_parse_from(["wizlight", "--json", "watch", "9877d5230f0a"]).unwrap();
        let single_json: Value = serde_json::from_str(
            &json_line(
                &cli,
                false,
                "9877d5230f0a",
                "2026-11-10T12:00:00.450Z",
                &second,
            )
            .unwrap(),
        )
        .unwrap();
        insta::assert_json_snapshot!(single_json, @r#"
        {
          "command": "watch",
          "ok": true,
          "result": {
            "b": 0,
            "c": 0,
            "dimming": 40,
            "g": 80,
            "mac": "9877d5230f0a",
            "r": 255,
            "rssi": -56,
            "sceneId": 0,
            "src": "udp",
            "state": true,
            "timestamp": "2026-11-10T12:00:00.450Z",
            "w": 0
          },
          "target": "9877d5230f0a"
        }
        "#);
    }

    #[tokio::test]
    async fn an_occupied_listener_address_is_reported_immediately() {
        let occupied = UdpSocket::bind(loopback(0)).await.expect("occupy address");
        let addr = occupied.local_addr().expect("address");
        let error = bind(addr).await.expect_err("must refuse occupied address");
        let message = error.to_string();
        assert!(message.contains("cannot watch"), "{message}");
        assert!(message.contains(&addr.to_string()), "{message}");
    }
}
