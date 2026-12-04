use phy_emulator::frame_codec::CanLogicalFrame;
use phy_emulator::virtual_bus::{BusEvent, NodeBehavior, VirtualCanBus, VirtualEcu};

fn main() {
    let mut bus = VirtualCanBus::new();

    let victim_idx = bus.add_node(VirtualEcu::new("ECU_Controls", NodeBehavior::Standard));
    let _carla_idx = bus.add_node(VirtualEcu::new("CARLA_EgoVehicle", NodeBehavior::Standard));
    let _attacker_idx = bus.add_node(VirtualEcu::new(
        "Physical_Attacker",
        NodeBehavior::BusOffAttacker {
            target_id: 0x100,
            inject_from_bit: 16,
            inject_count: 12,
        },
    ));

    println!("=== Simulação de Ataque Bus-Off na Camada Física ===");
    for seq in 0..35 {
        bus.nodes[victim_idx].enqueue_frame(CanLogicalFrame {
            id: 0x100,
            rtr: false,
            dlc: 4,
            data: [0xFF, 0xFF, 0xFF, seq, 0, 0, 0, 0],
        });
    }

    bus.run_bits(2500);

    for event in &bus.events {
        match event {
            BusEvent::BitError {
                node,
                bit_index,
                new_tec,
                new_state,
                ..
            } => {
                println!(
                    "[Bit {:04}] BitError em {} (pos {}) -> TEC = {:3} | Estado = {:?}",
                    bus.total_bits_simulated, node, bit_index, new_tec, new_state
                );
            }
            BusEvent::NodeEnteredBusOff { node, tec } => {
                println!(
                    "\n>>> ALERTA CRÍTICO: {} entrou em BUS-OFF (TEC = {}) e foi desconectado do barramento! <<<\n",
                    node, tec
                );
            }
            _ => {}
        }
    }
}
