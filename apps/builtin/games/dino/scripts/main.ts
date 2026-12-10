// Procedural Dino Dash. See LICENSE and SOURCE.json.
import { open, rgb } from "@dango/sdk/display";
import { at, boolArg, numberArg, Random, setAt } from "@dango/sdk/game";
import { request } from "@dango/sdk/native";
import { nowMs, print, sleep } from "@dango/sdk/system";

interface Obstacle {
  x: number;
  width: number;
  height: number;
  stems: number;
  passed: boolean;
}

interface Touch {
  presses: number;
}

function pixel(value: number): number {
  return Math.floor(value + 0.5);
}

function bodyColor(name: string): number {
  if (name === "green") return 0x37b950;
  if (name === "red") return 0xdc4632;
  if (name === "blue") return 0x4691eb;
  if (name === "purple") return 0x965fdc;
  if (name === "orange") return 0xf58723;
  return 0x535353;
}

export async function main(): Promise<void> {
  const screen = open();
  try {
    const info = screen.info();
    const width = info.width;
    const height = info.height;
    const random = new Random(numberArg("seed", nowMs(), 0));
    const duration = numberArg("run_ms", 0, 0);
    const frameMs = Math.floor(numberArg("frame_ms", 33, 16, 1000));
    const preset = (await request("app.string_arg", '["preset"]')) as string;
    const rawColor = (await request("app.string_arg", '["color"]')) as string;
    const presetScale = preset === "mini_blue" ? 0.85 : preset === "big_orange" ? 1.25 : 1;
    const presetColor = preset === "mini_blue" ? "blue" : preset === "big_orange" ? "orange" : "gray";
    const fallback = bodyColor(rawColor === "" ? presetColor : rawColor);
    const body = rgb((await request("app.rgb_arg", JSON.stringify(["body_color", fallback]))) as number);
    const scale = numberArg("scale", presetScale, 0.7, 1.6);
    const fontSize = Math.floor(numberArg("font_size", 24, 12, 40));
    const dinoWidth = 42 * scale;
    const dinoHeight = 48 * scale;
    const dinoX = pixel(numberArg("dino_x", 68, 32, width - dinoWidth));
    const ground = height - pixel(numberArg("ground_margin", 54, 25, 100));
    const gravity = numberArg("gravity", 0.42, 0.1, 4);
    const jump = numberArg("jump_v", -10, -40, -1);
    const initial = numberArg("scroll_v0", 2.1, 1, 10);
    const maximum = numberArg("scroll_max", Math.max(initial, 3.4), initial, 20);
    const acceleration = numberArg("scroll_acc", 0.0003, 0, 1);
    const spawnMin = Math.floor(numberArg("spawn_min", 175, 100, 500));
    const spawnMax = Math.floor(numberArg("spawn_max", 300, spawnMin, 800));
    const pin = Math.floor(numberArg("button_gpio", numberArg("key_gpio", -1, -1, 63), -1, 63));
    const mode = (await request("app.string_arg", '["input_mode"]')) as string;
    const touchEnabled = boolArg("enable_touch", mode !== "button");
    const buttonEnabled = pin >= 0 && boolArg("enable_button", true);
    const ink = rgb(0x243540);
    const empty = Array.from({ length: 0 }, (_, i) => ({ x: i, width: 0, height: 0, stems: 0, passed: false }));
    let obstacles = empty.slice(0, 0);
    let state = 0;
    let jumpHeight = 0;
    let speedY = 0;
    let speed = initial;
    let scroll = 0;
    let spawn = 160;
    let score = 0;
    let best = 0;
    let presses = 0;
    let held = false;

    function scaled(value: number): number {
      return pixel(value * scale);
    }

    function drawDino(): void {
      const y = ground - pixel(jumpHeight + dinoHeight);
      const step = state === 1 && jumpHeight === 0 && Math.floor(scroll / 12) % 2 === 0;
      screen.fillRoundRect(dinoX + scaled(7), y + scaled(20), scaled(30), scaled(21), 6, body);
      screen.fillTriangle(dinoX, y + scaled(18), dinoX + scaled(18), y + scaled(26),
        dinoX + scaled(12), y + scaled(36), body);
      screen.fillRoundRect(dinoX + scaled(22), y, scaled(22), scaled(22), 5, body);
      screen.fillRect(dinoX + scaled(35), y + scaled(15), scaled(9), scaled(4), rgb(0xf1d39d));
      screen.fillRect(dinoX + scaled(27), y + scaled(5), scaled(4), scaled(4), rgb(0xffffff));
      screen.fillRect(dinoX + scaled(34), y + scaled(26), scaled(9), scaled(4), body);
      screen.fillRect(dinoX + scaled(14), y + scaled(38), scaled(6), scaled(step ? 6 : 10), body);
      screen.fillRect(dinoX + scaled(29), y + scaled(38), scaled(6), scaled(step ? 10 : 6), body);
    }

    function drawCactus(o: Obstacle): void {
      const green = rgb(0x367562);
      const stem = Math.max(4, pixel(o.width / 4));
      const left = pixel(o.x);
      const middle = left + pixel(o.width / 2);
      screen.fillRoundRect(middle - pixel(stem / 2), ground - o.height, stem, o.height, 3, green);
      if (o.stems > 1) {
        screen.fillRoundRect(left, ground - pixel(o.height * 0.72), stem, pixel(o.height * 0.46), 3, green);
        screen.fillRect(left, ground - pixel(o.height * 0.36), pixel(o.width / 2), stem, green);
      }
      if (o.stems > 2) {
        screen.fillRoundRect(left + o.width - stem, ground - pixel(o.height * 0.59), stem, pixel(o.height * 0.35), 3, green);
        screen.fillRect(middle, ground - pixel(o.height * 0.30), pixel(o.width / 2), stem, green);
      }
    }

    function draw(): void {
      screen.begin(rgb(0xffe4b3));
      screen.fillCircle(pixel(width * 0.73), 118, 46, rgb(0xffb284));
      screen.fillTriangle(0, ground, pixel(width * 0.39), 208, pixel(width * 0.76), ground, rgb(0xe7ad84));
      screen.fillTriangle(pixel(width * 0.24), ground, pixel(width * 0.83), 246, width, ground, rgb(0xedbc8b));
      screen.fillRect(0, ground, width, height - ground, rgb(0xc98a58));
      screen.line(0, ground, width - 1, ground, ink);
      for (let i = 0; i <= 16; i++) {
        const x = 30 * i - pixel(scroll % 30);
        screen.fillRect(x, ground + 10 + 4 * (i % 3), 9, 2, rgb(0xeeb27a));
      }
      for (const obstacle of obstacles) drawCactus(obstacle);
      drawDino();
      screen.text(36, 24, `HI ${best}    ${score}`, { fontSize: fontSize, color: ink });
      if (state !== 1) {
        screen.fillRoundRect(width / 2 - 140, height / 2 - 58, 280, 100, 12, rgb(0xfff3d8));
        screen.text(width / 2 - 90, height / 2 - 44, state === 0 ? "DINO DASH" : "GAME OVER",
          { fontSize: 29, color: ink });
        screen.text(width / 2 - 84, height / 2 - 4, state === 0 ? "Tap to jump" : "Tap to retry",
          { fontSize: 20, color: ink });
      }
    }

    function setObstacle(i: number, x: number, o: Obstacle, passed: boolean): void {
      setAt(obstacles, i, { x: x, width: o.width, height: o.height, stems: o.stems, passed: passed });
    }

    draw();
    await screen.present();
    print("[dino] ready");
    const started = nowMs();
    let last = started;
    while (duration === 0 || nowMs() - started < duration) {
      const tick = nowMs();
      const frames = Math.min(2, Math.max(0.1, (tick - last) / frameMs));
      last = tick;
      const touch = (await request("input.touch", "[]")) as Touch;
      const button = buttonEnabled ? (await request("hardware.button", JSON.stringify([pin]))) as boolean : false;
      const jumpPressed = (touchEnabled && touch.presses !== presses) || (button && !held);
      presses = touch.presses;
      held = button;
      if (jumpPressed) {
        if (state !== 1) {
          state = 1;
          obstacles = empty.slice(0, 0);
          jumpHeight = 0;
          speedY = 0;
          speed = initial;
          score = 0;
          spawn = 160;
        }
        if (jumpHeight === 0) speedY = jump;
      }
      if (state === 1) {
        const travel = speed * frames;
        scroll += travel;
        speed = Math.min(maximum, speed + acceleration * frames);
        if (jumpHeight > 0 || speedY < 0) {
          jumpHeight = Math.max(0, jumpHeight - speedY * frames);
          speedY += gravity * frames;
        }
        spawn -= travel;
        if (spawn <= 0) {
          const stems = random.int(1, 3);
          obstacles.push({ x: width + 4, width: stems * 12, height: random.int(28, 52),
            stems: stems, passed: false });
          spawn = random.int(spawnMin, spawnMax);
        }
        for (let i = 0; i < obstacles.length; i++) {
          const o = at(obstacles, i);
          const x = o.x - travel;
          const passed = x + o.width < dinoX;
          if (passed && !o.passed) score++;
          best = Math.max(best, score);
          if (x + 5 < dinoX + dinoWidth - 4 && x + o.width - 5 > dinoX + 6 &&
              jumpHeight + 6 < o.height) {
            state = 2;
          }
          setObstacle(i, x, o, passed);
        }
        if (obstacles.length > 0 && at(obstacles, 0).x + at(obstacles, 0).width < -8) {
          obstacles = obstacles.slice(1, obstacles.length);
        }
        draw();
        await screen.present();
      }
      await sleep(Math.max(1, frameMs - (nowMs() - tick)));
    }

  } finally {
    screen.close();
  }
}
