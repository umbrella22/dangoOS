import { open, rgb } from "@embedts/sdk/display";
import { at, boolArg, numberArg } from "@embedts/sdk/game";
import { supports, readMotion, readBattery, buttonPressed, feedback } from "@embedts/sdk/device";
import { nowMs, print, sleep } from "@embedts/sdk/system";

export async function main(): Promise<void> {
  const screen = open();
  try {
    const start = nowMs();
    const duration = numberArg("duration_ms", 30000, 1000);
    const motion = await supports("sensor.motion", 1);
    const battery = await supports("power.battery", 1);
    const keys = await supports("input.button", 1);
    const outputs = await supports("output.feedback", 1);
    if (outputs && boolArg("outputs", false)) {
      const accepted = await feedback();
      print(`hardware: feedback=${accepted}`);
    }
    while (nowMs() - start < duration) {
      let accel = "Accel: --";
      let gyro = "Gyro: --";
      let mag = "Mag: --";
      let power = "Battery: --";
      let buttons = "Keys: --";
      if (motion) {
        let m = await readMotion(0);
        // Catch up to the last queued sample, not an unbounded live producer.
        const pending = Math.min(m.pending, 32);
        for (let i = 0; i < pending; i++) m = await readMotion(0);
        if (m.accelValid) accel = `Accel: ${m.ax} ${m.ay} ${m.az} mg`;
        if (m.gyroValid) gyro = `Gyro: ${m.gx} ${m.gy} ${m.gz} dps`;
        if (m.magValid) mag = `Mag: ${Math.floor(m.mx)} ${Math.floor(m.my)} ${Math.floor(m.mz)} uT`;
      }
      if (battery) {
        const b = await readBattery();
        if (b.valid) power = `Battery: ${b.percent}% ${b.millivolts}mV ${b.milliamps}mA`;
      }
      if (keys) {
        const left = await buttonPressed(2);
        const right = await buttonPressed(3);
        buttons = `Keys: left=${left} right=${right}`;
      }
      const lines = [`Motion=${motion} Battery=${battery}`, accel, gyro, mag, power, buttons];
      screen.begin(rgb(0x121b24));
      screen.text(38, 28, "Hardware Probe", { fontSize: 28, color: rgb(0xffe3ac) });
      for (let i = 0; i < lines.length; i++) {
        screen.text(38, 88 + i * 45, at(lines, i), { fontSize: 19, color: rgb(0xc8d8e8) });
      }
      await screen.present();
      await sleep(250);
    }
  } finally {
    screen.close();
  }
}
