#!/usr/bin/env python3
"""
Módulo de Detecção de Anomalias da Camada Física e Enlace (IDS)
Integrado ao Yes, CARLA CAN (vcan0 + carla.dbc) com exportação opcional para CSV (--export2csv).
"""

import argparse
import csv
import os
import time
from datetime import datetime
import can
import cantools

# Máscaras SocketCAN (include/uapi/linux/can/error.h)
CAN_ERR_FLAG = 0x20000000
CAN_ERR_CRTL = 0x00000004
CAN_ERR_PROT = 0x00000008
CAN_ERR_BUSOFF = 0x00000040
CAN_ERR_RESTARTED = 0x00000100


class PhysicalLayerIDS:
    def __init__(
        self,
        channel: str = "vcan0",
        dbc_path: str = "data/carla.dbc",
        export_csv: bool = False,
        csv_out: str = "",
    ):
        self.channel = channel
        self.db = cantools.database.load_file(dbc_path)
        self.export_csv = export_csv
        self.csv_path = ""
        self.csv_file = None
        self.csv_writer = None

        if self.export_csv:
            if csv_out:
                self.csv_path = csv_out
                os.makedirs(os.path.dirname(os.path.abspath(self.csv_path)), exist_ok=True)
            else:
                os.makedirs("logs", exist_ok=True)
                ts_str = datetime.now().strftime("%Y%m%d_%H%M%S")
                self.csv_path = os.path.join("logs", f"phy_ids_metrics_{ts_str}.csv")

            self.csv_file = open(self.csv_path, mode="w", newline="", encoding="utf-8")
            self.csv_writer = csv.writer(self.csv_file)
            self.csv_writer.writerow([
                "elapsed_ms",
                "event_type",
                "can_id",
                "bit_pos",
                "tec",
                "confinement_state",
                "error_rate_hz",
            ])

        self.start_time = time.monotonic()
        self.expected_periods = {}
        self.last_seen = {}
        for msg in self.db.messages:
            if msg.cycle_time and msg.cycle_time > 0:
                self.expected_periods[msg.frame_id] = msg.cycle_time / 1000.0

        self.bus = can.Bus(
            interface="socketcan",
            channel=self.channel,
            receive_own_messages=True,
            can_filters=[
                {"can_id": 0x000, "can_mask": 0x000, "extended": False},
                {"can_id": CAN_ERR_FLAG, "can_mask": CAN_ERR_FLAG, "extended": False},
            ],
        )

        self.error_burst_count = 0
        self.window_start = time.monotonic()
        self.current_tec = 0
        self.current_state = "ERROR_ACTIVE"

    def _log_event(self, event_type: str, can_id: str, bit_pos: int, tec: int, state: str):
        if not self.export_csv or self.csv_writer is None:
            return
        elapsed_ms = (time.monotonic() - self.start_time) * 1000.0
        self.csv_writer.writerow([
            f"{elapsed_ms:.3f}",
            event_type,
            can_id,
            bit_pos,
            tec,
            state,
            self.error_burst_count,
        ])
        self.csv_file.flush()

    def _update_burst_window(self):
        now = time.monotonic()
        if now - self.window_start > 1.0:
            self.error_burst_count = 0
            self.window_start = now
        self.error_burst_count += 1

    def analyze_error_frame(self, msg: can.Message):
        err_class = msg.arbitration_id & ~CAN_ERR_FLAG
        self._update_burst_window()

        if err_class & CAN_ERR_BUSOFF:
            self.current_tec = 256
            self.current_state = "BUS_OFF"
            self._log_event("BUS_OFF", "0x20000040", 0, self.current_tec, self.current_state)
            print("[IDS-CRÍTICO] Estado BUS-OFF detectado no barramento! ECU isolada eletricamente.")
        elif err_class & CAN_ERR_RESTARTED:
            self.current_tec = 0
            self.current_state = "ERROR_ACTIVE"
            self._log_event("RECOVERED", "0x20000100", 0, self.current_tec, self.current_state)
            print("[IDS-INFO] ECU recuperada do estado Bus-Off (128x11 bits recessivos concluídos).")
        elif err_class & CAN_ERR_PROT:
            tec = msg.data[6] if len(msg.data) >= 7 else 0
            bit_pos = msg.data[3] if len(msg.data) >= 4 else 0
            self.current_tec = tec
            self.current_state = "ERROR_PASSIVE" if tec > 127 else "ERROR_ACTIVE"
            self._log_event("BIT_ERROR", "0x2000000C", bit_pos, tec, self.current_state)

            if self.error_burst_count >= 5:
                print(
                    f"[IDS-ALERTA] Surto de falhas na camada física ({self.error_burst_count} erros/s) | "
                    f"Bit pos: {bit_pos} | TEC: {tec} ({self.current_state})"
                )

    def analyze_diagnostic_telemetry(self, msg: can.Message):
        ev_type, bit_pos, tec, is_passive = msg.data[0], msg.data[1], msg.data[2], msg.data[3]
        self._update_burst_window()

        if ev_type == 1:
            self.current_tec = tec
            self.current_state = "ERROR_PASSIVE" if is_passive else "ERROR_ACTIVE"
            self._log_event("BIT_ERROR_DIAG", "0x7FE", bit_pos, tec, self.current_state)
        elif ev_type == 2:
            self.current_tec = 256
            self.current_state = "BUS_OFF"
            self._log_event("BUS_OFF_DIAG", "0x7FE", bit_pos, 256, self.current_state)
        elif ev_type == 3:
            self.current_tec = 0
            self.current_state = "ERROR_ACTIVE"
            self._log_event("RECOVERED_DIAG", "0x7FE", 0, 0, self.current_state)

    def check_silence_anomalies(self):
        now = time.monotonic()
        for frame_id, period in self.expected_periods.items():
            if frame_id in self.last_seen:
                elapsed = now - self.last_seen[frame_id]
                if elapsed > (period * 3.0):
                    msg_name = self.db.get_message_by_frame_id(frame_id).name
                    self._log_event(
                        "SILENCE_TIMEOUT",
                        f"0x{frame_id:03X}",
                        0,
                        self.current_tec,
                        self.current_state,
                    )
                    print(
                        f"[IDS-SILÊNCIO] Perda de periodicidade em {msg_name} (0x{frame_id:03X}): "
                        f"{elapsed*1000:.1f} ms sem transmissão (esperado: {period*1000:.1f} ms)"
                    )
                    self.last_seen[frame_id] = now

    def run(self):
        print(f"=== Physical Layer IDS Ativo em {self.channel} ===")
        if self.export_csv:
            print(f"[CSV] Exportação ativada -> {self.csv_path}")
        else:
            print("[CSV] Exportação desativada (use --export2csv para gravar métricas)")
        print(f"Monitorando {len(self.expected_periods)} mensagens periódicas do DBC + Error Frames...\n")

        self._log_event("SESSION_START", "0x000", 0, 0, "ERROR_ACTIVE")
        try:
            while True:
                msg = self.bus.recv(timeout=0.05)
                if msg is not None:
                    if msg.is_error_frame or (msg.arbitration_id & CAN_ERR_FLAG):
                        self.analyze_error_frame(msg)
                    elif msg.arbitration_id == 0x7FE and len(msg.data) >= 4:
                        self.analyze_diagnostic_telemetry(msg)
                    else:
                        self.last_seen[msg.arbitration_id] = time.monotonic()

                self.check_silence_anomalies()
        except KeyboardInterrupt:
            print("\nEncerrando Physical Layer IDS.")
            if self.export_csv:
                print(f"[CSV] Arquivo salvo com sucesso: {self.csv_path}")
        finally:
            if self.csv_file is not None:
                self.csv_file.close()
            self.bus.shutdown()


def main():
    parser = argparse.ArgumentParser(description="Physical Layer IDS para Yes, CARLA CAN")
    parser.add_argument("--channel", default="vcan0", help="Interface SocketCAN (padrão: vcan0)")
    parser.add_argument("--dbc", default="data/carla.dbc", help="Caminho do arquivo DBC (padrão: data/carla.dbc)")
    parser.add_argument("--export2csv", action="store_true", help="Ativa a exportação das métricas para CSV")
    parser.add_argument("--csv-out", default="", help="Caminho opcional do arquivo CSV de saída")
    args = parser.parse_args()

    ids = PhysicalLayerIDS(
        channel=args.channel,
        dbc_path=args.dbc,
        export_csv=args.export2csv,
        csv_out=args.csv_out,
    )
    ids.run()


if __name__ == "__main__":
    main()
