// Flappy Flight on the S31 surface. See LICENSE and SOURCE.json.
import { open, rgb } from "@dango/sdk/display";
import { at, boolArg, numberArg, Random, setAt } from "@dango/sdk/game";
import { request, requestVoid } from "@dango/sdk/native";
import { nowMs, print, sleep } from "@dango/sdk/system";

interface Pipe {
  x: number;
  gap: number;
  passed: boolean;
}

interface Touch {
  presses: number;
}

function pixel(value: number): number {
  return Math.floor(value + 0.5);
}

export async function main(): Promise<void> {
  const screen = open();
  try {
    const info = screen.info();
    const width = info.width;
    const height = info.height;
    const duration = numberArg("run_time_ms", 180000, 0);
    const pin = Math.floor(numberArg("pin", numberArg("button_gpio", -1, -1, 63), -1, 63));
    const rawMode = (await request("app.string_arg", '["input_mode"]')) as string;
    const mode = rawMode === "" ? (pin < 0 ? "touch" : "button") : rawMode;
    const touchEnabled = boolArg("enable_touch", mode !== "button");
    const buttonEnabled = pin >= 0 && mode !== "touch";
    const random = new Random(numberArg("seed", nowMs(), 0));
    const floor = height - 42;
    const birdX = Math.floor(width * 0.26);
    const radius = 16;
    const gapSize = 126;
    const pipeWidth = 46;
    const ink = rgb(0x19473b);
    const empty = Array.from({ length: 0 }, (_, i) => ({ x: i, gap: 0, passed: false }));
    let pipes = empty.slice(0, 0);
    let birdY = floor * 0.45;
    let velocity = 0;
    let scroll = 0;
    let state = 0;
    let score = 0;
    let best = 0;
    let spawn = 0;
    let lastGap = floor / 2;
    let presses = 0;
    let held = false;

    function drawPipe(left: number, offset: number, length: number, top: boolean): void {
      const x = pixel(left);
      const y = pixel(offset);
      const h = pixel(length);
      if (h <= 0) return;
      screen.fillRoundRect(x, y, pipeWidth, h, 6, ink);
      screen.fillRect(x + 3, y, pipeWidth - 6, h, rgb(0x62ba4c));
      screen.fillRect(x + 9, y, 7, h, rgb(0x9ad36a));
      const rim = top ? y + h - 13 : y;
      screen.fillRoundRect(x - 5, rim, pipeWidth + 10, 13, 4, ink);
      screen.fillRoundRect(x - 3, rim + 2, pipeWidth + 6, 9, 3, rgb(0x81ca59));
    }

    function draw(): void {
      screen.begin(rgb(0x71cee2));
      for (let i = 0; i < 4; i++) {
        const x = pixel((95 + 156 * i - (scroll * 0.24) % (width + 128) + width + 128) % (width + 128) - 64);
        const y = 56 + i % 3 * 47;
        screen.fillRoundRect(x, y + 12, 90, 24, 12, rgb(0xfaf4dc));
        screen.fillCircle(x + 26, y + 14, 15, rgb(0xfaf4dc));
        screen.fillCircle(x + 52, y + 10, 18, rgb(0xfaf4dc));
      }
      screen.fillTriangle(0, floor, pixel(width * 0.3), floor - 88, pixel(width * 0.66), floor, rgb(0x91ca87));
      screen.fillTriangle(pixel(width * 0.38), floor, pixel(width * 0.78), floor - 68, width, floor, rgb(0xa9d991));
      for (const pipe of pipes) {
        drawPipe(pipe.x, 0, pipe.gap - gapSize / 2, true);
        drawPipe(pipe.x, pipe.gap + gapSize / 2, floor - pipe.gap - gapSize / 2, false);
      }
      screen.fillRect(0, floor, width, 42, rgb(0xe7c778));
      screen.fillRect(0, floor, width, 9, rgb(0x4da64d));
      for (let i = 0; i <= 24; i++) {
        const x = i * 22 - pixel(scroll % 22);
        screen.line(x, floor + 11, x + 8, floor + 18, rgb(0xc3a766));
      }
      const y = pixel(state === 0 ? birdY + 5 * Math.sin(nowMs() / 160) : birdY);
      const wing = pixel(Math.sin(nowMs() / 75) * 5);
      screen.fillRoundRect(birdX - 19, y - 15, 38, 30, 14, rgb(0xef9630));
      screen.fillCircle(birdX, y, 14, rgb(0xffd827));
      screen.fillRoundRect(birdX - 20, y + wing - 3, 19, 12, 6, rgb(0xffec8a));
      screen.fillCircle(birdX + 9, y - 5, 8, rgb(0xfff9df));
      screen.fillCircle(birdX + 12, y - 5, 3, rgb(0x342d25));
      screen.fillRoundRect(birdX + 12, y + 3, 14, 7, 3, rgb(0xee7042));
      screen.text(width / 2 - 12, 18, "" + score, { fontSize: 34, color: ink });
      if (state !== 1) {
        screen.fillRoundRect(width / 2 - 136, height / 2 + 20, 272, 92, 12, rgb(0xfff0bf));
        screen.text(width / 2 - 106, height / 2 + 30, state === 0 ? "FLAPPY BIRD" : "GAME OVER",
          { fontSize: 28, color: ink });
        screen.text(width / 2 - 101, height / 2 + 72,
          state === 0 ? "Tap to fly" : `Best ${best}  Tap to retry`, { fontSize: 18, color: ink });
      }
    }

    draw();
    await screen.present();
    print("[flappybird] ready");
    const started = nowMs();
    let last = started;
    while (duration === 0 || nowMs() - started < duration) {
      const tick = nowMs();
      const elapsed = Math.min(66, Math.max(1, tick - last));
      const frames = elapsed / 33;
      last = tick;
      const touch = (await request("input.touch", "[]")) as Touch;
      const button = buttonEnabled ? (await request("hardware.button", JSON.stringify([pin]))) as boolean : false;
      const flap = (touchEnabled && touch.presses !== presses) || (button && !held);
      presses = touch.presses;
      held = button;
      if (flap) {
        if (state !== 1) {
          birdY = floor * 0.45;
          score = 0;
          pipes = empty.slice(0, 0);
          spawn = 0;
          lastGap = floor / 2;
          state = 1;
        }
        velocity = -7.4;
        await requestVoid("audio.tone", "[760,42]");
      }
      if (state === 1) {
        const travel = 3.15 * frames;
        scroll += travel;
        velocity += 0.82 * frames;
        birdY += velocity * frames;
        spawn -= elapsed;
        if (spawn <= 0) {
          lastGap = Math.max(112, Math.min(floor - 112, lastGap + random.int(-60, 60)));
          pipes.push({ x: width + 10, gap: lastGap, passed: false });
          spawn = 1750;
        }
        let hit = birdY + radius >= floor || birdY - radius < 0;
        let point = false;
        for (let i = 0; i < pipes.length; i++) {
          const pipe = at(pipes, i);
          const x = pipe.x - travel;
          const passed = x + pipeWidth < birdX - radius;
          if (passed && !pipe.passed) {
            score++;
            best = Math.max(best, score);
            point = true;
          }
          if (x < birdX + radius - 3 && x + pipeWidth > birdX - radius + 3 &&
              Math.abs(birdY - pipe.gap) + radius - 3 > gapSize / 2) hit = true;
          setAt(pipes, i, { x: x, gap: pipe.gap, passed: passed });
        }
        if (pipes.length > 0 && at(pipes, 0).x + pipeWidth < -8) pipes = pipes.slice(1, pipes.length);
        if (hit) {
          state = 2;
          birdY = Math.max(radius, Math.min(floor - radius, birdY));
          await requestVoid("audio.tone", "[210,140]");
        } else if (point) {
          await requestVoid("audio.tone", "[1040,70]");
        }
        draw();
        await screen.present();
      } else if (state === 0) {
        draw();
        await screen.present();
      }
      await sleep(Math.max(1, 33 - (nowMs() - tick)));
    }
  } finally {
    screen.close();
  }
}
