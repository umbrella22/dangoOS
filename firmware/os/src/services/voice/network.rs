//! One connection per turn. No automatic retry can duplicate a paid request.
use super::{config::Config, protocol};
use crate::{formats::http::Response, platform::drivers::radio::https};
use alloc::vec;
use embassy_net::Stack;
use embassy_time::{Duration, Instant};

#[inline(never)]
pub(super) async fn answer(
    stack: Stack<'static>,
    config: &Config,
    id: u32,
    text: &str,
    turn: &mut https::TurnTls,
) -> Result<(), &'static str> {
    use super::storage::device::{run, Job, Output};
    let opened_at = Instant::now();
    run(Job::Open {
        id,
        text: text.into(),
        transient: true,
    })
    .await?;
    log::info!(
        "voice: responses session={id} prepared_ms={}",
        opened_at.elapsed().as_millis()
    );
    loop {
        answer_round(stack, config, id, turn).await?;
        let mut called = false;
        loop {
            let Output::Tool(call) = run(Job::NextTool).await? else {
                unreachable!()
            };
            let Some(call) = call else {
                break;
            };
            let result = crate::apps::agent::execute(call.action).await;
            run(Job::ToolResult(call, result)).await?;
            called = true;
            embassy_futures::yield_now().await;
        }
        if !called {
            return Ok(());
        }
        run(Job::NextRound).await?;
    }
}
#[inline(never)]
async fn answer_round(
    stack: Stack<'static>,
    config: &Config,
    id: u32,
    turn: &mut https::TurnTls,
) -> Result<(), &'static str> {
    use super::storage::device::{run, Job, Output};
    let prepared_at = Instant::now();
    let mut rx = vec![0; super::deepseek::TCP_STREAM_RX_BYTES];
    let mut tx = vec![0; 8192];
    let Output::Number(context_bytes) = run(Job::ContextBytes).await? else {
        unreachable!()
    };
    let prefix = protocol::responses::prefix(config);
    let suffix = protocol::responses::suffix();
    let body_bytes = prefix
        .len()
        .checked_add(context_bytes as usize)
        .and_then(|n| n.checked_add(suffix.len()))
        .ok_or("AI 上下文长度不可表示")?;
    // Read the initial context block before opening the socket. The usual voice
    // turn fits in one block and sends the entire body in one write.
    let Output::Bytes(mut bytes, first) = run(Job::ContextRead(0, vec![0; 2048])).await? else {
        unreachable!()
    };
    if first == 0 || first as u32 > context_bytes {
        return Err("AI 上下文读取长度无效");
    }
    let mut offset = first as u32;
    let mut body = prefix.into_bytes();
    body.extend_from_slice(&bytes[..first]);
    if offset == context_bytes {
        body.extend_from_slice(suffix.as_bytes());
    }
    log::info!(
        "voice: responses session={id} context_bytes={context_bytes} read_ms={}",
        prepared_at.elapsed().as_millis()
    );
    let request = protocol::responses::head(config, body_bytes).into_bytes();
    let mut tls = https::connect(
        stack,
        &config.chat.url,
        config.proxy,
        &mut rx,
        &mut tx,
        request,
        Some(turn),
    )
    .await
    .map_err(|error| {
        log::warn!("voice: responses session={id} connect={error}");
        "无法连接 AI 服务，请检查地址或代理"
    })?;
    tls.set_idle_timeout(Duration::from_secs(90));
    tls.write_plain(&body).await.map_err(|error| {
        log::warn!("voice: responses session={id} send={error}");
        "AI 请求发送失败"
    })?;
    drop(body);
    if offset < context_bytes {
        while offset < context_bytes {
            let Output::Bytes(buffer, n) = run(Job::ContextRead(offset, bytes)).await? else {
                unreachable!()
            };
            bytes = buffer;
            if n == 0 || n as u32 > context_bytes - offset {
                return Err("AI 上下文读取长度无效");
            }
            tls.write_plain(&bytes[..n])
                .await
                .map_err(|_| "AI 上下文发送失败")?;
            offset += n as u32;
            embassy_futures::yield_now().await;
        }
        tls.write_plain(suffix.as_bytes())
            .await
            .map_err(|_| "AI 请求发送失败")?;
    }
    log::info!("voice: responses session={id} request sent");
    let mut response = Response::new(tls);
    let head = response.head().await?;
    log::info!("voice: responses session={id} HTTP status={}", head.status);
    match head.status {
        200 => (),
        401 | 403 => return Err("AI 服务认证失败"),
        429 => return Err("AI 服务额度或速率受限"),
        _ => return Err("AI 服务请求失败"),
    }
    if !head
        .content_type
        .as_deref()
        .and_then(|s| s.split(';').next())
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("text/event-stream"))
    {
        return Err("AI 服务未返回 SSE 文字流");
    }
    loop {
        let n = response.read(&mut bytes).await?;
        if n == 0 {
            return Err("AI 回复流提前结束");
        }
        let Output::Block(buffer, done) = run(Job::Feed(id, bytes, n)).await? else {
            unreachable!()
        };
        bytes = buffer;
        if done {
            return Ok(());
        }
        embassy_futures::yield_now().await;
    }
}
