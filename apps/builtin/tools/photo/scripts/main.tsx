import { open, rgb } from "@embedts/sdk/display";
import { at, numberArg } from "@embedts/sdk/game";
import { getStringArg, readTouch } from "@embedts/sdk/device";
import { drawPhoto, listPhotos, removePhoto } from "@dango/album";
import { nowMs, print, sleep } from "@embedts/sdk/system";

export async function main(): Promise<void> {
  const screen = open();
  try {
    const info = screen.info();
    const width = info.width;
    const height = info.height;
    const ink = rgb("#e7edf1");
    const subtle = rgb("#95a7b5");
    const tileColor = rgb("#1a2938");
    const tileWidth = Math.floor((width - 32) / 3);
    const tileHeight = Math.floor((height - 108) / 3);
    const gridTop = 50;
    const pageSize = 9;
    const rawDir = await getStringArg("dir");
    const dir = rawDir === "" ? "photos" : rawDir;
    let files = await listPhotos(dir);
    let first = 0;
    let selected = -1;
    let confirming = false;
    let message = "";
    let dirty = true;
    let lastRelease = 0;
    const started = nowMs();
    const duration = numberArg("run_time_ms", 180000, 1000);
    print(`[photo] found ${files.length} image(s)`);

    function control(x: number, y: number, w: number, text: string, color: number): void {
      <canvas screen={screen}>
        <pad x={x} y={y} width={w} height={36} radius={5} fill={color}
          text={text} insetX={12} insetY={8} fontSize={16} color={ink} />
      </canvas>;
    }

    while (nowMs() - started < duration) {
      if (dirty) {
        screen.begin(rgb("#101922"));
        if (selected < 0) {
          <canvas screen={screen}>
            <text x={38} y={13} text="Photo" fontSize={25} color={ink} />
            <text x={width - 140} y={18} text={`${files.length} photos`} fontSize={16} color={subtle} />
          </canvas>;
          for (let i = 0; i < pageSize && first + i < files.length; i++) {
            const x = 8 + i % 3 * (tileWidth + 8);
            const y = gridTop + Math.floor(i / 3) * (tileHeight + 8);
            const file = at(files, first + i);
            screen.fillRoundRect(x, y, tileWidth, tileHeight, 4, tileColor);
            const drawn = await drawPhoto(dir, file, x + 4, y + 4, tileWidth - 8, tileHeight - 8);
            if (!drawn) {
              screen.text(x + 16, y + tileHeight / 2 - 8, "Load failed", { fontSize: 14, color: subtle });
            }
          }
          if (files.length === 0) {
            screen.text(38, height / 2, `No photos in ${dir}`, { fontSize: 20, color: subtle });
          }
          const y = height - 58;
          if (first > 0) control(38, y, 104, "Previous", tileColor);
          if (first + pageSize < files.length) control(width - 130, y, 104, "Next", tileColor);
        } else {
          const file = at(files, selected);
          screen.text(38, 12, file, { fontSize: 16, color: ink });
          screen.text(width - 98, 32, `${selected + 1} / ${files.length}`, { fontSize: 14, color: subtle });
          const drawn = await drawPhoto(dir, file, 8, 52, width - 16, height - 118);
          if (!drawn) {
            screen.text(38, height / 2 - 15, "Image load failed", { fontSize: 25, color: ink });
          }
          const y = height - 58;
          if (confirming) {
            screen.fillRoundRect(82, height / 2 - 65, width - 164, 119, 8, rgb("#303947"));
            screen.text(102, height / 2 - 40, "Delete photo?", { fontSize: 24, color: ink });
            control(102, height / 2 + 2, 100, "Cancel", tileColor);
            control(width - 202, height / 2 + 2, 100, "Delete", rgb("#8b423d"));
          } else {
            control(38, y, 76, "Back", tileColor);
            control(128, y, 76, "Prev", tileColor);
            control(218, y, 76, "Next", tileColor);
            control(width - 118, y, 92, "Delete", rgb("#703d3b"));
          }
          if (message !== "") screen.text(38, 32, message, { fontSize: 14, color: ink });
        }
        await screen.present();
        dirty = false;
      }

      const touch = await readTouch(0);
      if (touch.releases !== lastRelease) {
        lastRelease = touch.releases;
        const x = touch.endX;
        const y = touch.endY;
        const dx = x - touch.startX;
        const dy = y - touch.startY;
        const tap = Math.max(Math.abs(dx), Math.abs(dy)) < 30;
        if (confirming) {
          if (tap && y >= height / 2 + 2 && y < height / 2 + 38 && ((x >= 102 && x <= 202) || (x >= width - 202 && x <= width - 102))) {
            confirming = false;
            dirty = true;
            if (x >= width - 202) {
              const removed = await removePhoto(dir, at(files, selected));
              if (removed) {
                files = await listPhotos(dir);
                selected = Math.min(selected, files.length - 1);
                first = Math.floor(Math.max(0, selected) / pageSize) * pageSize;
              } else {
                message = "Delete failed";
              }
            }
          }
        } else if (selected < 0) {
          const previous = dy > 42 || (tap && y >= height - 58 && y < height - 22 && x < 142);
          const next = dy < -42 || (tap && y >= height - 58 && y < height - 22 && x > width - 130);
          if (previous && first > 0) {
            first -= pageSize;
            dirty = true;
          } else if (next && first + pageSize < files.length) {
            first += pageSize;
            dirty = true;
          } else if (tap && x >= 8 && y >= gridTop) {
            const column = Math.floor((x - 8) / (tileWidth + 8));
            const row = Math.floor((y - gridTop) / (tileHeight + 8));
            const index = first + row * 3 + column;
            if (column < 3 && row < 3 && index < files.length &&
                (x - 8) % (tileWidth + 8) < tileWidth && (y - gridTop) % (tileHeight + 8) < tileHeight) {
              selected = index;
              dirty = true;
            }
          }
        } else if (tap || Math.abs(dx) > 52) {
          message = "";
          if (tap && y >= height - 58 && y < height - 22 && x >= width - 118) confirming = true;
          else if (dx > 52 || (tap && y >= height - 58 && y < height - 22 && x >= 128 && x < 204)) {
            selected = (selected - 1 + files.length) % files.length;
          } else if (dx < -52 || (tap && y >= height - 58 && y < height - 22 && x >= 218 && x < 294)) {
            selected = (selected + 1) % files.length;
          } else if (tap) {
            first = Math.floor(selected / pageSize) * pageSize;
            selected = -1;
          }
          dirty = true;
        }
      }
      await sleep(20);
    }
  } finally {
    screen.close();
  }
}
