// Touch puzzle for S31. The application license covers the original Lua game.
import { open, rgb } from "@embedts/sdk/display";
import { Random, at, numberArg, setAt } from "@embedts/sdk/game";
import { readTouch, tone, supports } from "@embedts/sdk/device";
import { nowMs, print, sleep } from "@embedts/sdk/system";

interface Tile {
  value: number;
  from: number;
  to: number;
}

const palette = [
  0xcdc4bb, 0xeee4da, 0xede0c8, 0xf2b179, 0xf59563, 0xf67c5f,
  0xf65e3b, 0xedcf72, 0xedcc61, 0xedc850, 0xedc53f, 0xedc22e,
];

function tileColor(value: number): number {
  let power = 0;
  for (let n = value; n > 1; n = n / 2) power++;
  return power < palette.length ? at(palette, power) : 0x3a8acd;
}

function index(direction: number, lane: number, offset: number): number {
  if (direction === 0) return lane * 4 + offset;
  if (direction === 1) return lane * 4 + 3 - offset;
  if (direction === 2) return offset * 4 + lane;
  return (3 - offset) * 4 + lane;
}

function canMove(board: number[]): boolean {
  for (let i = 0; i < 16; i++) {
    const value = at(board, i);
    if (value === 0 || (i % 4 < 3 && at(board, i + 1) === value) ||
        (i < 12 && at(board, i + 4) === value)) return true;
  }
  return false;
}

function pixel(value: number): number {
  return Math.floor(value + 0.5);
}

export async function main(): Promise<void> {
  const screen = open();
  try {
    const sound = await supports("output.tone", 1);
    const info = screen.info();
    const stage = Math.min(numberArg("target_size", 480, 240, 800), Math.min(info.width, info.height));
    const gap = Math.max(5, Math.floor(stage * 0.014));
    const cell = Math.floor((stage * 0.82 - gap * 5) / 4);
    const size = 4 * cell + 5 * gap;
    const bx = Math.floor((info.width - size) / 2);
    const by = Math.floor((info.height - size) / 2 + stage * 0.06);
    const duration = numberArg("run_time_ms", 0, 0);
    const random = new Random(numberArg("seed", nowMs(), 0));
    let board: number[] = Array.from({ length: 16 }, (_, i) => i * 0);
    let score = 0;
    let best = 0;
    let won = false;
    let over = false;
    let moves: Tile[] = [];

    function addTile(): void {
      const empty: number[] = [];
      for (let i = 0; i < 16; i++) if (at(board, i) === 0) empty.push(i);
      if (empty.length > 0) {
        const index = at(empty, random.int(0, empty.length - 1));
        setAt(board, index, random.int(1, 10) === 10 ? 4 : 2);
      }
    }

    function slide(direction: number): number {
      const next: number[] = Array.from({ length: 16 }, (_, i) => i * 0);
      const tiles: Tile[] = [];
      let gained = 0;
      let moved = false;
      for (let lane = 0; lane < 4; lane++) {
        const occupied: number[] = [];
        for (let offset = 0; offset < 4; offset++) {
          const source = index(direction, lane, offset);
          if (at(board, source) !== 0) occupied.push(source);
        }
        let output = 0;
        for (let i = 0; i < occupied.length; i++) {
          const source = at(occupied, i);
          const target = index(direction, lane, output);
          const value = at(board, source);
          tiles.push({ value: value, from: source, to: target });
          moved = moved || source !== target;
          if (i + 1 < occupied.length && value === at(board, at(occupied, i + 1))) {
            i++;
            tiles.push({ value: value, from: at(occupied, i), to: target });
            setAt(next, target, 2 * value);
            gained += 2 * value;
            won = won || value === 1024;
            moved = true;
          } else {
            setAt(next, target, value);
          }
          output++;
        }
      }
      if (!moved) return -1;
      moves = tiles;
      board = next;
      score += gained;
      best = Math.max(best, score);
      return gained;
    }

    function drawTile(value: number, from: number, to: number, progress: number): void {
      const column = from % 4 + (to % 4 - from % 4) * progress;
      const row = Math.floor(from / 4) + (Math.floor(to / 4) - Math.floor(from / 4)) * progress;
      const x = pixel(bx + gap + (gap + cell) * column);
      const y = pixel(by + gap + (gap + cell) * row);
      screen.fillRoundRect(x, y, cell, cell, 7, rgb(tileColor(value)));
      if (value > 0) {
        const font = Math.min(Math.floor(cell / 3), value >= 1024 ? 20 : 30);
        const label = "" + value;
        let digits = 1;
        for (let n = value; n >= 10; n = Math.floor(n / 10)) digits++;
        const textX = x + pixel((cell - digits * font * 0.57) / 2);
        const textY = y + pixel((cell - font) / 2);
        screen.text(textX, textY, label,
          { fontSize: font, color: rgb(value <= 4 ? 0x5b544d : 0xfffaf4) });
      }
    }

    function draw(progress: number): void {
      screen.begin("#f8f5ef");
      <canvas screen={screen}>
        <text x={bx} y={by - 48} text="2048" fontSize={34} color="#776e65" />
        <text x={bx + pixel(size * 0.34)} y={by - 40} text={`Score ${score}   Best ${best}`} fontSize={16} color="#776e65" />
        <rect x={bx} y={by} width={size} height={size} radius={10} fill="#bbada0" />
      </canvas>;
      for (let i = 0; i < 16; i++) drawTile(progress < 1 ? 0 : at(board, i), i, i, 1);
      if (progress < 1) {
        for (const tile of moves) drawTile(tile.value, tile.from, tile.to, progress);
      }
      if (progress === 1 && (won || over)) {
        <canvas screen={screen}>
          <rect x={bx + pixel(size * 0.19)} y={by + pixel(size * 0.39)} width={pixel(size * 0.62)} height={80} radius={10} fill="#fff4e0" />
          <text x={bx + pixel(size * 0.25)} y={by + pixel(size * 0.42)} text={over ? "GAME OVER" : "2048!"} fontSize={24} color="#614c3a" />
          <text x={bx + pixel(size * 0.25)} y={by + pixel(size * 0.49)} text={over ? "Swipe to restart" : "Keep going"} fontSize={16} color="#614c3a" />
        </canvas>;
      }
    }

    addTile();
    addTile();
    draw(1);
    await screen.present();
    print("[game_2048] ready");
    if (sound) await tone(660, 80);
    const started = nowMs();
    let lastRelease = 0;
    while (duration === 0 || nowMs() - started < duration) {
      const touch = await readTouch(0);
      if (touch.releases !== lastRelease) {
        lastRelease = touch.releases;
        const dx = touch.endX - touch.startX;
        const dy = touch.endY - touch.startY;
        if (Math.max(Math.abs(dx), Math.abs(dy)) >= 44) {
          if (over) {
            board = Array.from({ length: 16 }, (_, i) => i * 0);
            score = 0;
            won = false;
            over = false;
            addTile();
            addTile();
            if (sound) await tone(660, 80);
          } else {
            const direction = Math.abs(dx) > Math.abs(dy) ? (dx > 0 ? 1 : 0) : (dy > 0 ? 3 : 2);
            const gained = slide(direction);
            if (gained >= 0) {
              if (sound) await tone(gained > 0 ? 920 : 360, gained > 0 ? 80 : 48);
              for (let frame = 1; frame <= 3; frame++) {
                draw(1 - (4 - frame) * (4 - frame) / 16);
                await screen.present();
              }
              addTile();
              over = !canMove(board);
              if (over && sound) await tone(180, 220);
            } else {
              if (sound) await tone(150, 70);
            }
          }
          draw(1);
          await screen.present();
        }
      }
      await sleep(16);
    }
  } finally {
    screen.close();
  }
}
