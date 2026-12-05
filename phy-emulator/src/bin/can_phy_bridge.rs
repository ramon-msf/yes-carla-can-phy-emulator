use phy_emulator::socketcan_raw::{RawCanFrame, RawCanSocket, CAN_ERR_FLAG};
use phy_emulator::virtual_bus::{BusEvent, ErrorState, NodeBehavior, VirtualCanBus, VirtualEcu};
use std::collections::VecDeque;
use std::env;
use std::thread;
use std::time::{Duration, Instant};

const ATTACK_CTRL_ID: u16 = 0x7FF;
const DIAG_TELEMETRY_ID: u32 = 0x7FE;

fn send_diagnostic_telemetry(sock: &RawCanSocket, event_type: u8, bit_pos: usize, tec: u16) {
    let diag = RawCanFrame {
        can_id: DIAG_TELEMETRY_ID,
        can_dlc: 4,
        __pad: 0,
        __res0: 0,
        __res1: 0,
        data: [
            event_type,
            (bit_pos & 0xFF) as u8,
            tec.min(255) as u8,
            if tec > 127 { 1 } else { 0 },
            0,
            0,
            0,
            0,
        ],
    };
    let _ = sock.write_raw(&diag);
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let main_iface = args.get(1).map(|s| s.as_str()).unwrap_or("vcan0");
    let phy_iface = args.get(2).map(|s| s.as_str()).unwrap_or("vcan1");
    let bitrate: u64 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(500_000);

    let sock_main = RawCanSocket::open(main_iface)
        .unwrap_or_else(|e| panic!("Erro ao abrir interface principal {}: {}", main_iface, e));
    let sock_phy = RawCanSocket::open(phy_iface)
        .unwrap_or_else(|e| panic!("Erro ao abrir interface física {}: {}", phy_iface, e));

    let mut bus = VirtualCanBus::new();
    let vehicle_ecu_idx = bus.add_node(VirtualEcu::new("CARLA_Vehicle_ECU", NodeBehavior::Standard));
    let attacker_ecu_idx = bus.add_node(VirtualEcu::new("PHY_Attacker_ECU", NodeBehavior::Standard));

    // Filtro anti-eco para quadros do atacante encaminhados de vcan1 -> vcan0
    let mut injected_echo_filter: VecDeque<(u32, u8, [u8; 8])> = VecDeque::with_capacity(64);

    // Controle de persistência do estado Bus-Off enquanto o jammer 0x7FF estiver armado
    let mut attack_armed = false;
    let mut vehicle_in_bus_off = false;

    let tick_interval = Duration::from_millis(1);
    let bits_per_tick = ((bitrate as f64) * 0.001).round() as usize;

    println!("=== CAN Physical Layer Bridge (Modelo B Unificado) Iniciada ===");
    println!("Interface Principal (Yes, CARLA CAN): {}", main_iface);
    println!("Interface Física / Atacante: {}", phy_iface);
    println!("Bitrate simulado: {} bps ({:.2} µs/bit)", bitrate, 1_000_000.0 / bitrate as f64);
    println!("Roteamento ativo: vcan1 -> arbitragem física -> vcan0 (sem cangw)");
    println!("Aguardando quadros... (Ctrl+C para encerrar)\n");

    loop {
        let loop_start = Instant::now();

        // 1. Ler quadros vindos do barramento principal (vcan0)
        while let Ok(Some(raw)) = sock_main.try_read() {
            if (raw.can_id & CAN_ERR_FLAG) != 0 || raw.can_id == DIAG_TELEMETRY_ID {
                continue;
            }

            // Ignora quadros que foram injetados pelo próprio bridge a partir do vcan1
            if let Some(pos) = injected_echo_filter
                .iter()
                .position(|&(id, dlc, data)| id == raw.can_id && dlc == raw.can_dlc && data == raw.data)
            {
                injected_echo_filter.remove(pos);
                continue;
            }

            // Se a ECU do veículo está isolada em Bus-Off enquanto o ataque está ativo, não enfileira novos quadros
            if vehicle_in_bus_off && attack_armed {
                continue;
            }

            if let Some(logical) = RawCanSocket::to_logical(&raw) {
                bus.nodes[vehicle_ecu_idx].enqueue_frame(logical);
            }
        }

        // 2. Ler comandos e quadros de ataque vindos de vcan1
        while let Ok(Some(raw)) = sock_phy.try_read() {
            if let Some(logical) = RawCanSocket::to_logical(&raw) {
                if logical.id == ATTACK_CTRL_ID && logical.dlc >= 5 {
                    let enable = logical.data[0] == 1;
                    let target_id = u16::from_be_bytes([logical.data[1], logical.data[2]]) & 0x7FF;
                    let inject_from = logical.data[3] as usize;
                    let inject_count = logical.data[4] as usize;

                    if enable {
                        attack_armed = true;
                        bus.nodes[attacker_ecu_idx].behavior = NodeBehavior::BusOffAttacker {
                            target_id,
                            inject_from_bit: inject_from,
                            inject_count,
                        };
                        println!(
                            "[PHY-CTRL] Monitoramento/Injeção ARMADO -> Alvo ID: 0x{:03X} | Bit inicial: {} | Duração: {} bits",
                            target_id, inject_from, inject_count
                        );
                    } else {
                        attack_armed = false;
                        bus.nodes[attacker_ecu_idx].behavior = NodeBehavior::Standard;
                        println!("[PHY-CTRL] Modo de injeção DESARMADO.");

                        if vehicle_in_bus_off {
                            vehicle_in_bus_off = false;
                            let err_frame = RawCanSocket::build_restarted_frame();
                            let _ = sock_main.write_raw(&err_frame);
                            send_diagnostic_telemetry(&sock_main, 3, 0, 0);
                            println!(
                                "[PHY-INFO] CARLA_Vehicle_ECU recuperada de Bus-Off após desarme (128x11 bits recessivos)."
                            );
                        }
                    }
                } else {
                    // Quadros dos scripts nativos de ataque do Yes, CARLA CAN (spoofing, fuzzing, DoS)
                    bus.nodes[attacker_ecu_idx].enqueue_frame(logical);
                }
            }
        }

        // 3. Avançar a simulação física bit a bit
        bus.run_bits(bits_per_tick);

        // 4. Processar eventos físicos e encaminhar quadros vencedores do atacante para vcan0
        for event in bus.events.drain(..) {
            match event {
                BusEvent::FrameTransmitted { tx_node, frame } => {
                    if tx_node == "PHY_Attacker_ECU" {
                        let out_raw = RawCanFrame {
                            can_id: frame.id as u32,
                            can_dlc: frame.dlc,
                            __pad: 0,
                            __res0: 0,
                            __res1: 0,
                            data: frame.data,
                        };
                        if injected_echo_filter.len() >= 64 {
                            injected_echo_filter.pop_front();
                        }
                        injected_echo_filter.push_back((out_raw.can_id, out_raw.can_dlc, out_raw.data));
                        let _ = sock_main.write_raw(&out_raw);
                    }
                }
                BusEvent::BitError {
                    node,
                    bit_index,
                    new_tec,
                    new_state,
                    ..
                } => {
                    if vehicle_in_bus_off && attack_armed {
                        continue;
                    }
                    let is_passive = new_state == ErrorState::ErrorPassive;
                    let err_frame = RawCanSocket::build_bit_error_frame(bit_index, new_tec, is_passive);
                    let _ = sock_main.write_raw(&err_frame);
                    send_diagnostic_telemetry(&sock_main, 1, bit_index, new_tec);
                    println!(
                        "[PHY-ERR] BitError em {} (bit {}) -> TEC: {:3} ({:?})",
                        node, bit_index, new_tec, new_state
                    );
                }
                BusEvent::NodeEnteredBusOff { node, tec } => {
                    if !vehicle_in_bus_off {
                        vehicle_in_bus_off = true;
                        let err_frame = RawCanSocket::build_bus_off_frame();
                        let _ = sock_main.write_raw(&err_frame);
                        send_diagnostic_telemetry(&sock_main, 2, 0, tec);
                        println!(
                            "[PHY-CRIT] {} entrou em BUS-OFF (TEC={})!",
                            node, tec
                        );
                    }
                }
                BusEvent::NodeRecoveredBusOff { node } => {
                    if !attack_armed && vehicle_in_bus_off {
                        vehicle_in_bus_off = false;
                        let err_frame = RawCanSocket::build_restarted_frame();
                        let _ = sock_main.write_raw(&err_frame);
                        send_diagnostic_telemetry(&sock_main, 3, 0, 0);
                        println!(
                            "[PHY-INFO] {} recuperado de Bus-Off (128x11 bits recessivos).",
                            node
                        );
                    }
                }
                _ => {}
            }
        }

        let elapsed = loop_start.elapsed();
        if elapsed < tick_interval {
            thread::sleep(tick_interval - elapsed);
        }
    }
}
