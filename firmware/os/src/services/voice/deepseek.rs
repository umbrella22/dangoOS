//! DeepSeek's whole-file speech recognition contract.
use super::capture::{MAX_PCM_BYTES, RATE};
use crate::{
    formats::http::Url,
    services::audio::{wav, Format},
};
use alloc::{format, string::String};

const ASR_URL: &str = "https://api.deepseek.com/v1/tools/asr";
pub(super) const TTS_REQUEST_BYTES: usize = 64 * 1024;
// Keep room for a full TLS record plus queued SSE/PCM while the previous
// record is being parsed or played. These per-connection buffers use PSRAM.
#[cfg(target_os = "none")]
pub(super) const TCP_STREAM_RX_BYTES: usize = 32 * 1024;
// Bound the HTTP JSON envelope on the device, independently of the legacy
// Realtime transcript/console limit. The full decoded text goes to Responses.
const ASR_JSON_BYTES: usize = 32 * 1024;

struct Upload {
    head: String,
    part: String,
    wave: [u8; 44],
    end: String,
}

impl Upload {
    fn new(url: &Url, key: &str, boundary: &str, pcm_bytes: usize) -> Result<Self, &'static str> {
        if !(2..=MAX_PCM_BYTES).contains(&pcm_bytes) {
            return Err("录音长度无效");
        }
        let wave = wav::pcm16_header(
            Format {
                rate: RATE as u32,
                channels: 1,
            },
            pcm_bytes as u32,
        )
        .map_err(|_| "录音格式无效")?;
        let part = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"speech.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
        );
        let end = format!("\r\n--{boundary}--\r\n");
        let length = part.len() + wave.len() + pcm_bytes + end.len();
        let head = format!(
            "POST {} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {key}\r\nContent-Type: multipart/form-data; boundary={boundary}\r\nAccept: application/json\r\nAccept-Encoding: identity\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n",
            url.path,
            url.authority()
        );
        Ok(Self {
            head,
            part,
            wave,
            end,
        })
    }
}

fn transcript(body: &[u8]) -> Result<String, &'static str> {
    if body.len() > ASR_JSON_BYTES {
        return Err("转写服务响应过大");
    }
    let invalid = "转写服务响应无效";
    let mut value: serde_json::Value = serde_json::from_slice(body).map_err(|_| invalid)?;
    match value.get_mut("text").map(serde_json::Value::take) {
        Some(serde_json::Value::String(text)) if !text.trim().is_empty() => Ok(text),
        Some(serde_json::Value::String(_)) => Err("未识别到语音，请再试一次"),
        _ => Err(invalid),
    }
}

fn tts_body(text: &str) -> Result<String, &'static str> {
    let body = format!(
        "{{\"text\":{},\"format\":\"pcm\"}}",
        super::json_string(text)
    );
    if body.len() > TTS_REQUEST_BYTES {
        return Err("回复过长，无法播放");
    }
    Ok(body)
}

#[cfg(target_os = "none")]
pub(super) async fn speak(
    stack: embassy_net::Stack<'static>,
    config: &super::config::Config,
    id: u32,
    text: &str,
    turn: &mut crate::platform::drivers::radio::https::TurnTls,
) -> Result<(), &'static str> {
    use crate::{formats::http::Response, platform::drivers::radio::https, services::audio};
    use alloc::{sync::Arc, vec};
    use embassy_time::{with_timeout, Duration, Instant, Timer};

    struct Producer(Arc<audio::speech::Playback>);
    impl Drop for Producer {
        fn drop(&mut self) {
            self.0.abort();
        }
    }

    let requested = Instant::now();
    let url = Url::parse("https://api.deepseek.com/v1/tools/tts").expect("fixed TTS URL");
    let body = tts_body(text)?;
    let head = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nAccept-Encoding: identity\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        url.path,
        url.authority(),
        config.chat.key,
        body.len()
    );
    let mut rx = vec![0; TCP_STREAM_RX_BYTES];
    let mut tx = vec![0; 2048];
    let mut tls = https::connect(
        stack,
        &url,
        config.proxy,
        &mut rx,
        &mut tx,
        head.into_bytes(),
        Some(turn),
    )
    .await
    .map_err(|_| "无法连接 DeepSeek 播放服务")?;
    tls.set_idle_timeout(Duration::from_secs(90));
    for block in body.as_bytes().chunks(4096) {
        tls.write_plain(block)
            .await
            .map_err(|_| "播放请求发送失败")?;
    }
    drop(body);
    let mut response = Response::new(tls);
    let head = response.head().await.map_err(|_| "播放服务响应无效")?;
    if head.status != 200 {
        log::warn!("voice: tts HTTP status={}", head.status);
        return Err(match head.status {
            401 | 403 => "DeepSeek 播放服务认证失败",
            429 => "DeepSeek 播放服务请求超限",
            503 | 504 => "DeepSeek 播放服务正忙或超时",
            _ => "DeepSeek 播放服务请求失败",
        });
    }
    let media = head
        .content_type
        .as_deref()
        .and_then(|t| t.split(';').next())
        .map(str::trim);
    if !matches!(media, Some("application/octet-stream" | "audio/pcm")) {
        log::warn!("voice: tts unexpected PCM content type");
        return Err("播放服务未返回 PCM 音频");
    }
    let playback = Producer(Arc::new(audio::speech::Playback::new()?));
    let start_playback = || {
        let buffered_ms = playback.0.buffered_ms();
        audio::task::start_speech(Arc::clone(&playback.0))?;
        log::info!(
            "voice: tts playback session={id} buffered_ms={buffered_ms} request_ms={}",
            requested.elapsed().as_millis()
        );
        super::device::phase(id, super::Phase::Speaking);
        Ok::<(), &'static str>(())
    };
    let mut block = vec![0; 2049];
    let mut carry = 0;
    let mut started = false;
    let mut received = 0;
    loop {
        let n = response.read(&mut block[carry..]).await.map_err(|error| {
            log::warn!("voice: tts read failed session={id} pcm_bytes={received}: {error}");
            "播放音频中断"
        })?;
        if n == 0 {
            if carry != 0 || received == 0 {
                return Err("播放音频为空或不完整");
            }
            break;
        }
        received += n;
        let end = carry + n;
        let complete = end & !1;
        if complete != 0 {
            while !playback.0.enqueue(&block[..complete])? {
                if !started {
                    start_playback()?;
                    started = true;
                }
                Timer::after_millis(5).await;
            }
            if !started && playback.0.buffered_ms() >= audio::speech::START_BUFFER_MS {
                start_playback()?;
                started = true;
            }
        }
        carry = end - complete;
        if carry != 0 {
            block[0] = block[complete];
        }
    }
    drop(response);
    let remaining_ms = playback.0.input_done();
    log::info!("voice: tts received session={id} pcm_bytes={received} buffered_ms={remaining_ms}");
    if !started {
        start_playback()?;
    }
    // Allow the outstanding PCM to play, plus codec startup, I2S drain and stop.
    with_timeout(
        Duration::from_millis(remaining_ms + 5_000),
        playback.0.done.wait(),
    )
    .await
    .map_err(|_| "播放音频停止超时")??;
    log::info!("voice: tts complete session={id} pcm_bytes={received}");
    Ok(())
}

#[cfg(target_os = "none")]
pub(super) async fn transcribe(
    stack: embassy_net::Stack<'static>,
    config: &super::config::Config,
    id: u32,
    turn: &mut crate::platform::drivers::radio::https::TurnTls,
) -> Result<String, &'static str> {
    use super::{device, Phase, MIN_RECORDING_MS};
    use crate::{
        formats::http::Response, platform::drivers::radio::https, services::audio::capture,
    };
    use alloc::{vec, vec::Vec};
    use embassy_time::{with_timeout, Duration, Timer};

    loop {
        let status = capture::status(id)?;
        if let Some(error) = status.error {
            return Err(error);
        }
        if status.finish || status.closed {
            device::phase(id, Phase::Transcribing);
        }
        if status.closed {
            device::recorded(id, status.ms);
            if u64::from(status.ms) < MIN_RECORDING_MS {
                return Err("录音过短，请说完后再按 AI 键");
            }
            break;
        }
        if let Some(bytes) = status.next_block_bytes {
            capture::replenish(id, bytes)?;
        }
        Timer::after_millis(10).await;
    }
    let recording = capture::take_recording(id)?;
    let pcm_bytes = recording.queued();
    let mut nonce = [0; 16];
    getrandom::getrandom(&mut nonce).map_err(|_| "语音随机数不可用")?;
    let boundary = crate::formats::hex::encode(&nonce);
    let url = Url::parse(ASR_URL).expect("fixed ASR URL");
    let upload = Upload::new(&url, &config.chat.key, &boundary, pcm_bytes)?;
    with_timeout(Duration::from_secs(120), async {
        let mut rx = vec![0; 4096];
        let mut tx = vec![0; 16 * 1024];
        let mut tls = https::connect(
            stack,
            &url,
            config.proxy,
            &mut rx,
            &mut tx,
            upload.head.into_bytes(),
            Some(turn),
        )
        .await
        .map_err(|_| "无法连接 DeepSeek 转写服务")?;
        let send_error = "录音上传失败";
        tls.write_plain(upload.part.as_bytes())
            .await
            .map_err(|_| send_error)?;
        tls.write_plain(&upload.wave)
            .await
            .map_err(|_| send_error)?;
        for block in recording
            .chunks(pcm_bytes)
            .flat_map(|pcm| pcm.chunks(16 * 1024))
        {
            tls.write_plain(block).await.map_err(|_| send_error)?;
            embassy_futures::yield_now().await;
        }
        tls.write_plain(upload.end.as_bytes())
            .await
            .map_err(|_| send_error)?;
        log::info!("voice: asr upload session={id} pcm_bytes={pcm_bytes}");
        // The request owns the PSRAM recording only until all audio is sent.
        drop(recording);

        let mut http = Response::new(tls);
        let head = http.head().await.map_err(|_| "转写服务响应无效")?;
        let error = match head.status {
            200 => None,
            401 | 403 => Some("DeepSeek 转写服务认证失败"),
            408 | 504 => Some("DeepSeek 转写服务超时"),
            429 => Some("DeepSeek 转写服务请求超限"),
            503 => Some("DeepSeek 转写服务正忙"),
            _ => Some("DeepSeek 转写服务请求失败"),
        };
        if let Some(error) = error {
            log::warn!("voice: asr HTTP status={}", head.status);
            return Err(error);
        }
        if head
            .length
            .is_some_and(|length| length > ASR_JSON_BYTES as u64)
        {
            return Err("转写服务响应过大");
        }
        let mut body = Vec::new();
        let mut block = vec![0; 2048];
        loop {
            let n = http
                .read(&mut block)
                .await
                .map_err(|_| "无法读取转写内容")?;
            if n == 0 {
                break;
            }
            if n > ASR_JSON_BYTES - body.len() {
                return Err("转写服务响应过大");
            }
            body.extend_from_slice(&block[..n]);
        }
        let text = transcript(&body)?;
        log::info!("voice: asr complete session={id} text_bytes={}", text.len());
        device::transcript(id, &text);
        Ok(text)
    })
    .await
    .map_err(|_| "等待 DeepSeek 转写超时")?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_minute_multipart_length_includes_wave_and_both_boundaries() {
        let url = Url::parse(ASR_URL).unwrap();
        let upload = Upload::new(&url, "test-key", "sampleboundary", 2_880_000).unwrap();
        assert!(upload.head.starts_with("POST /v1/tools/asr HTTP/1.1\r\n"));
        assert!(upload
            .head
            .contains("\r\nAuthorization: Bearer test-key\r\n"));
        assert!(upload
            .part
            .starts_with("--sampleboundary\r\nContent-Disposition: form-data; name=\"file\""));
        assert_eq!(upload.end, "\r\n--sampleboundary--\r\n");
        let length = upload.part.len() + 44 + 2_880_000 + upload.end.len();
        assert!(upload
            .head
            .contains(&format!("\r\nContent-Length: {length}\r\n")));
        assert_eq!(&upload.wave[..4], b"RIFF");
        assert_eq!(
            u32::from_le_bytes(upload.wave[24..28].try_into().unwrap()),
            24_000
        );
        assert_eq!(
            u32::from_le_bytes(upload.wave[40..44].try_into().unwrap()),
            2_880_000
        );
        assert!(Upload::new(&url, "test-key", "sampleboundary", MAX_PCM_BYTES + 2).is_err());
    }

    #[test]
    fn batch_transcript_passes_full_text_beyond_realtime_transcript_limit() {
        let text = "团子请读取设备状态。".repeat(110);
        assert!(text.len() > crate::services::voice::TRANSCRIPT_BYTES);
        let body = serde_json::json!({"text":text, "request_id":"test", "duration_ms":60000});
        assert_eq!(transcript(body.to_string().as_bytes()).unwrap(), text);
        assert!(transcript(br#"{"text":"  "}"#).is_err());
        assert!(transcript(br#"{"error":"missing text"}"#).is_err());
    }

    #[test]
    fn tts_request_preserves_the_final_text_and_counts_its_json_encoding() {
        let text = "你好，团子！\n\"你好\"";
        let body: serde_json::Value = serde_json::from_str(&tts_body(text).unwrap()).unwrap();
        assert_eq!(body["text"], text);
        assert_eq!(body["format"], "pcm");
        assert!(tts_body(&"\"".repeat(TTS_REQUEST_BYTES / 2)).is_err());
    }
}
