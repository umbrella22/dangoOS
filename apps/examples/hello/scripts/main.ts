import { open, rgb } from "@embedts/sdk/display";
import { exists, readText, writeText } from "@embedts/sdk/storage";
import { parseJsonNumber, print, sleep } from "@embedts/sdk/system";

export async function main(): Promise<void> {
  const counter = "/data/hello_push.count";
  let count = 1;
  if (await exists(counter)) count = parseJsonNumber(await readText(counter), 0) + 1;
  await writeText(counter, `${count}\n`);
  print(`hello_push: launch ${count}`);

  const screen = open();
  try {
    const info = screen.info();
    const radius = 24;
    let x = info.width / 2;
    let y = info.height / 2;
    let dx = 5;
    let dy = 3;
    while (true) {
      x += dx;
      y += dy;
      if (x < radius || x > info.width - radius) dx = -dx;
      if (y < radius || y > info.height - radius) dy = -dy;
      screen.begin(rgb(0x172336));
      screen.fillCircle(x, y, radius, rgb(0xe88d42));
      screen.text(150, 200, `Hello Push #${count}`, { color: rgb(0xffffff), fontSize: 24 });
      await screen.present();
      await sleep(33);
    }
  } finally {
    screen.close();
  }
}
