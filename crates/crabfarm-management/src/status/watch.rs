//! Bounded polling and command orchestration over an injected status source.

use super::terminal::TerminalGuard;
use super::{
    IpcWatchSource, MAX_WATCH_INTERVAL_SECS, MIN_WATCH_INTERVAL_MS, WatchSource, WatchState,
    format_watch_frame, format_watch_offline, render_ansi_frame,
};
use super::{WatchDelta, WatchSample};
use crate::config;
use std::future::Future;
use std::io::{ErrorKind, Write};
use std::time::{Duration, Instant};

/// Parse `--interval <SECS>` for `crabfarm status --watch`.
pub fn parse_watch_interval(s: &str) -> Result<Duration, String> {
    let secs: f64 = s
        .trim()
        .parse()
        .map_err(|_| format!("invalid interval `{s}`: expected seconds (e.g. 1 or 0.5)"))?;
    if !secs.is_finite() || secs <= 0.0 {
        return Err(format!(
            "invalid interval `{s}`: must be a finite number greater than 0"
        ));
    }
    let min_secs = MIN_WATCH_INTERVAL_MS as f64 / 1000.0;
    if secs < min_secs {
        return Err(format!(
            "interval `{s}` is too small (minimum is {min_secs}s)"
        ));
    }
    if secs > MAX_WATCH_INTERVAL_SECS as f64 {
        return Err(format!(
            "interval `{s}` is too large (maximum is {MAX_WATCH_INTERVAL_SECS}s)"
        ));
    }
    let ms = (secs * 1000.0).round() as u64;
    Ok(Duration::from_millis(ms.max(MIN_WATCH_INTERVAL_MS)))
}

/// Core testable watch loop. Returns the final formatted frame (for printing
/// after leaving the alternate screen on TTY) when stopped cleanly.
pub async fn watch_loop<W, S, Stop>(
    out: &mut W,
    interval: Duration,
    ansi: bool,
    color: bool,
    source: &mut S,
    stop: Stop,
) -> std::io::Result<Option<String>>
where
    W: Write,
    S: WatchSource,
    Stop: Future<Output = ()>,
{
    let started = Instant::now();
    let mut state = WatchState::default();
    let mut ticker = tokio::time::interval(interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut stop = std::pin::pin!(stop);
    let mut tick_count: u64 = 0;
    let mut last_state: Option<(WatchSample, WatchDelta, Duration)> = None;

    loop {
        tokio::select! {
            biased;
            _ = &mut stop => break,
            _ = ticker.tick() => {}
        }

        let sample = tokio::select! {
            biased;
            _ = &mut stop => break,
            s = source.poll() => s,
        };

        let now_inst = Instant::now();
        let elapsed = now_inst.saturating_duration_since(started);
        let (frame, delta) = match sample.reply {
            Some(ref r) => {
                let delta = state.record(&r.local, &r.counters, now_inst);
                let live = format_watch_frame(
                    &r.local,
                    &r.peers,
                    &r.counters,
                    sample.now_unix,
                    interval,
                    elapsed,
                    &delta,
                    sample.unresponsive.as_deref(),
                    color,
                    false,
                );
                (live, delta)
            }
            None => {
                state.note_disconnected();
                let live = format_watch_offline(
                    interval,
                    elapsed,
                    sample.unresponsive.as_deref(),
                    color,
                    false,
                );
                (live, WatchDelta::default())
            }
        };
        last_state = Some((sample, delta, elapsed));

        let write_res = if ansi {
            out.write_all(render_ansi_frame(&frame).as_bytes())
                .and_then(|()| out.flush())
        } else {
            let prefix = if tick_count > 0 { "\n" } else { "" };
            out.write_all(prefix.as_bytes())
                .and_then(|()| out.write_all(frame.as_bytes()))
                .and_then(|()| out.flush())
        };
        match write_res {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::BrokenPipe => return Ok(None),
            Err(e) => return Err(e),
        }
        tick_count += 1;
    }

    let final_frame = last_state.map(|(sample, delta, elapsed)| match sample.reply {
        Some(ref r) => format_watch_frame(
            &r.local,
            &r.peers,
            &r.counters,
            sample.now_unix,
            interval,
            elapsed,
            &delta,
            sample.unresponsive.as_deref(),
            color,
            true,
        ),
        None => format_watch_offline(
            interval,
            elapsed,
            sample.unresponsive.as_deref(),
            color,
            true,
        ),
    });

    Ok(final_frame)
}

/// Run `crabfarm status --watch` until Ctrl+C.
pub fn run_watch(interval: Duration) -> i32 {
    let Ok(data_dir) = config::data_dir() else {
        eprintln!("crabfarm: cannot find the data directory");
        return 1;
    };
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        eprintln!("crabfarm: failed to start async runtime");
        return 1;
    };

    let guard = TerminalGuard::enter();
    let ansi = guard.ansi;
    let color = guard.color;

    let result = rt.block_on(async {
        let mut source = IpcWatchSource::new(data_dir);
        let mut stdout = std::io::stdout();
        let stop = async {
            let _ = tokio::signal::ctrl_c().await;
        };
        watch_loop(&mut stdout, interval, ansi, color, &mut source, stop).await
    });

    // Leave alternate screen before printing the final snapshot to scrollback.
    drop(guard);

    match result {
        Ok(Some(final_frame)) if ansi => {
            let mut stdout = std::io::stdout();
            let _ = stdout.write_all(final_frame.as_bytes());
            let _ = stdout.flush();
            0
        }
        Ok(_) => 0,
        Err(e) => {
            eprintln!("crabfarm: {e}");
            1
        }
    }
}
