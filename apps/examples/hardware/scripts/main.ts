import { open, rgb } from "@dango/sdk/display";
import { at, boolArg, numberArg } from "@dango/sdk/game";
import { request } from "@dango/sdk/native";
import { nowMs, print, sleep } from "@dango/sdk/system";

interface Snapshot {
  available: number;
  valid: number;
  accel: number[];
  gyro: number[];
  magnetic: number[];
  soc: number;
  voltage_mv: number;
  current_ma: number;
  button_pins: number[];
  button_pressed: number[];
}

export async function main(): Promise<void> {
  const screen = open();
  try {
    const start = nowMs();
    const duration = numberArg("duration_ms", 30000, 1000);
    const outputs = boolArg("outputs", false);
    if (outputs) {
      const accepted = (await request("hardware.feedback", "[]")) as boolean;
      print(`hardware: feedback=${accepted}`);
    }
    while (nowMs() - start < duration) {
      const s = (await request("hardware.snapshot", "[]")) as Snapshot;
      screen.begin(rgb(0x121b24));
      screen.text(38, 28, "Hardware Probe", { fontSize: 28, color: rgb(0xffe3ac) });
      const lines = [
        `Available ${s.available}   Valid ${s.valid}`,
        `Accel: ${at(s.accel, 0)} ${at(s.accel, 1)} ${at(s.accel, 2)}`,
        `Gyro: ${at(s.gyro, 0)} ${at(s.gyro, 1)} ${at(s.gyro, 2)}`,
        `Mag: ${Math.floor(at(s.magnetic, 0))} ${Math.floor(at(s.magnetic, 1))} ${Math.floor(at(s.magnetic, 2))} uT`,
        `Battery: ${s.soc}% ${s.voltage_mv}mV ${s.current_ma}mA`,
        `Keys: ${at(s.button_pins, 0)}=${at(s.button_pressed, 0)}  ${at(s.button_pins, 1)}=${at(s.button_pressed, 1)}`,
      ];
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
