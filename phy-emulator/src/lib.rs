pub mod socketcan_raw;
pub mod frame_codec;
pub mod virtual_bus;

#[cfg(test)]
mod tests {
    use super::frame_codec::*;
    use super::virtual_bus::*;

    #[test]
    fn test_roundtrip_encoding_decoding() {
        let frame = CanLogicalFrame {
            id: 0x123,
            rtr: false,
            dlc: 4,
            data: [0xDE, 0xAD, 0xBE, 0xEF, 0, 0, 0, 0],
        };

        let bitstream = frame.to_physical_bitstream();
        let decoded = CanLogicalFrame::from_physical_bitstream(&bitstream)
            .expect("Falha ao decodificar quadro CAN válido");

        assert_eq!(frame, decoded);
    }

    #[test]
    fn test_bit_stuffing_insertion_on_zeros() {
        let frame = CanLogicalFrame {
            id: 0x000,
            rtr: false,
            dlc: 2,
            data: [0x00, 0x00, 0, 0, 0, 0, 0, 0],
        };

        let bitstream = frame.to_physical_bitstream();
        let check_region = &bitstream[..bitstream.len() - 7];
        let mut count = 1;
        for i in 1..check_region.len() {
            if check_region[i] == check_region[i - 1] {
                count += 1;
                assert!(count <= 5, "Violação de bit stuffing detectada no índice {}", i);
            } else {
                count = 1;
            }
        }
    }

    #[test]
    fn test_crc_error_detection() {
        let frame = CanLogicalFrame {
            id: 0x2A0,
            rtr: false,
            dlc: 2,
            data: [0x55, 0xAA, 0, 0, 0, 0, 0, 0],
        };

        let mut bitstream = frame.to_physical_bitstream();
        bitstream[22] ^= 1;

        let result = CanLogicalFrame::from_physical_bitstream(&bitstream);
        assert!(matches!(result, Err(FrameDecodeError::CrcMismatch { .. })));
    }

    #[test]
    fn test_stuff_error_detection() {
        let malformed_bitstream = vec![0, 0, 0, 0, 0, 0, 1, 0, 1, 0];
        let result = CanLogicalFrame::from_physical_bitstream(&malformed_bitstream);
        assert!(matches!(
            result,
            Err(FrameDecodeError::BitStuffingViolation { bit_index: 5 })
        ));
    }

    #[test]
    fn test_wired_and_bit_arbitration() {
        let mut bus = VirtualCanBus::new();
        let ecu_high_prio = bus.add_node(VirtualEcu::new("ECU_Brakes", NodeBehavior::Standard));
        let ecu_low_prio = bus.add_node(VirtualEcu::new("ECU_Lights", NodeBehavior::Standard));
        let ecu_monitor = bus.add_node(VirtualEcu::new("IDS_Monitor", NodeBehavior::Standard));

        // Ambas enfileiram no exato mesmo instante
        let f_high = CanLogicalFrame {
            id: 0x100,
            rtr: false,
            dlc: 2,
            data: [0x11, 0x22, 0, 0, 0, 0, 0, 0],
        };
        let f_low = CanLogicalFrame {
            id: 0x200,
            rtr: false,
            dlc: 2,
            data: [0x33, 0x44, 0, 0, 0, 0, 0, 0],
        };

        bus.nodes[ecu_high_prio].enqueue_frame(f_high.clone());
        bus.nodes[ecu_low_prio].enqueue_frame(f_low.clone());

        // Simula 300 bits (suficiente para ambos os quadros serem transmitidos em sequência)
        bus.run_bits(300);

        // O monitor deve ter recebido primeiro 0x100 e depois 0x200, sem erros
        assert_eq!(bus.nodes[ecu_monitor].rx_queue.len(), 2);
        assert_eq!(bus.nodes[ecu_monitor].rx_queue[0], f_high);
        assert_eq!(bus.nodes[ecu_monitor].rx_queue[1], f_low);
        assert_eq!(bus.nodes[ecu_high_prio].tec, 0);
        assert_eq!(bus.nodes[ecu_low_prio].tec, 0);
    }

    #[test]
    fn test_bus_off_attack_progression() {
        let mut bus = VirtualCanBus::new();
        let victim = bus.add_node(VirtualEcu::new("ECU_Brakes", NodeBehavior::Standard));
        let _attacker = bus.add_node(VirtualEcu::new(
            "Attacker_Node",
            NodeBehavior::BusOffAttacker {
                target_id: 0x100,
                inject_from_bit: 16, // Logo após o campo de arbitragem
                inject_count: 16,    // Injeta 10 bits dominantes consecutivos
            },
        ));

        // A vítima tenta enviar mensagens continuamente
        for i in 0..40 {
            bus.nodes[victim].enqueue_frame(CanLogicalFrame {
                id: 0x100,
                rtr: false,
                dlc: 2,
                data: [0xFF, i as u8, 0, 0, 0, 0, 0, 0], // Payload recessivo (0xFF) facilita Bit Error
            });
        }

        // Roda 3000 bits (~6 ms a 500 kbps)
        bus.run_bits(4000);

        // Verifica que o TEC atingiu 256 e a ECU vítima entrou em BUS-OFF durante o ataque
        let entered_bus_off = bus.events.iter().any(|e| {
            matches!(
                e,
                BusEvent::NodeEnteredBusOff { node, tec } if node == "ECU_Brakes" && *tec == 256
            )
        });
        assert!(entered_bus_off, "A ECU vítima não atingiu Bus-Off (TEC=256)");
    }
}
