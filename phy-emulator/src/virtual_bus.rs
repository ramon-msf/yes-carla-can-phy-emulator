use crate::frame_codec::CanLogicalFrame;
use std::collections::VecDeque;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorState {
    ErrorActive,
    ErrorPassive,
    BusOff,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BusEvent {
    FrameTransmitted {
        tx_node: String,
        frame: CanLogicalFrame,
    },
    ArbitrationLost {
        loser_node: String,
        bit_index: usize,
    },
    BitError {
        node: String,
        bit_index: usize,
        expected: u8,
        observed: u8,
        new_tec: u16,
        new_state: ErrorState,
    },
    NodeEnteredBusOff {
        node: String,
        tec: u16,
    },
    NodeRecoveredBusOff {
        node: String,
    },
}

/// Modo de operação de um nó na camada física
#[derive(Debug, Clone)]
pub enum NodeBehavior {
    /// ECU padrão compatível com ISO 11898-1
    Standard,
    /// Nó atacante que aguarda o fim da arbitragem de um ID alvo e força bits dominantes (0)
    BusOffAttacker {
        target_id: u16,
        inject_from_bit: usize,
        inject_count: usize,
    },
}

#[derive(Debug, Clone)]
pub struct VirtualEcu {
    pub name: String,
    pub behavior: NodeBehavior,
    pub tec: u16,
    pub rec: u16,
    pub state: ErrorState,
    pub tx_queue: VecDeque<CanLogicalFrame>,
    pub rx_queue: VecDeque<CanLogicalFrame>,
    // Estado interno de transmissão/recepção
    current_tx_bits: Option<Vec<u8>>,
    tx_bit_pos: usize,
    arbitration_won: bool,
    unstuffed_count_in_tx: usize,
    same_bit_streak: u8,
    last_tx_bit: u8,
    bus_off_recovery_sequences: u16,
    recessive_streak: u16,
}

impl VirtualEcu {
    pub fn new(name: &str, behavior: NodeBehavior) -> Self {
        Self {
            name: name.to_string(),
            behavior,
            tec: 0,
            rec: 0,
            state: ErrorState::ErrorActive,
            tx_queue: VecDeque::new(),
            rx_queue: VecDeque::new(),
            current_tx_bits: None,
            tx_bit_pos: 0,
            arbitration_won: false,
            unstuffed_count_in_tx: 0,
            same_bit_streak: 0,
            last_tx_bit: 2,
            bus_off_recovery_sequences: 0,
            recessive_streak: 0,
        }
    }

    pub fn enqueue_frame(&mut self, frame: CanLogicalFrame) {
        if self.state != ErrorState::BusOff {
            self.tx_queue.push_back(frame);
        }
    }

    fn update_error_state(&mut self, events: &mut Vec<BusEvent>) {
        let prev_state = self.state;
        if self.tec > 255 {
            self.state = ErrorState::BusOff;
            self.current_tx_bits = None;
            self.tx_queue.clear(); // Descarta fila pendente ao entrar em Bus-Off
            if prev_state != ErrorState::BusOff {
                events.push(BusEvent::NodeEnteredBusOff {
                    node: self.name.clone(),
                    tec: self.tec,
                });
            }
        } else if self.tec > 127 || self.rec > 127 {
            self.state = ErrorState::ErrorPassive;
        } else {
            self.state = ErrorState::ErrorActive;
        }
    }

    fn prepare_next_tx(&mut self) {
        if self.state == ErrorState::BusOff {
            self.current_tx_bits = None;
            return;
        }
        if self.current_tx_bits.is_none() {
            if let Some(frame) = self.tx_queue.front() {
                self.current_tx_bits = Some(frame.to_physical_bitstream());
                self.tx_bit_pos = 0;
                self.arbitration_won = false;
                self.unstuffed_count_in_tx = 0;
                self.same_bit_streak = 0;
                self.last_tx_bit = 2;
            }
        }
    }
}

pub struct VirtualCanBus {
    pub nodes: Vec<VirtualEcu>,
    pub events: Vec<BusEvent>,
    pub total_bits_simulated: u64,
    rx_buffer: Vec<u8>,
    bus_idle: bool,
    intermission_bits_left: u8,
    error_flag_bits_left: u8,
}

impl VirtualCanBus {
    pub fn new() -> Self {
        Self {
            nodes: Vec::new(),
            events: Vec::new(),
            total_bits_simulated: 0,
            rx_buffer: Vec::new(),
            bus_idle: true,
            intermission_bits_left: 0,
            error_flag_bits_left: 0,
        }
    }

    pub fn add_node(&mut self, ecu: VirtualEcu) -> usize {
        let idx = self.nodes.len();
        self.nodes.push(ecu);
        idx
    }

    /// Avança a simulação do barramento por 1 período de bit (ex: 2 µs a 500 kbps)
    pub fn step_bit(&mut self) {
        self.total_bits_simulated += 1;

        // 1. Tratamento de Error Frame ativo no barramento (6 bits dominantes)
        if self.error_flag_bits_left > 0 {
            self.error_flag_bits_left -= 1;
            self.rx_buffer.clear();
            if self.error_flag_bits_left == 0 {
                // Após Error Flag + Error Delimiter (8 bits), entra em Intermission (3 bits)
                self.intermission_bits_left = 11;
            }
            return;
        }

        // 2. Tratamento de Intermission / Delimiter (barramento recessivo = 1)
        if self.intermission_bits_left > 0 {
            self.intermission_bits_left -= 1;
            self.tick_bus_off_recovery(1);
            if self.intermission_bits_left == 0 {
                self.bus_idle = true;
            }
            return;
        }

        // 3. Se o barramento está ocioso, nós com fila pendente iniciam transmissão (SOF)
        if self.bus_idle {
            let mut any_starting = false;
            for node in &mut self.nodes {
                node.prepare_next_tx();
                if node.current_tx_bits.is_some() {
                    any_starting = true;
                }
            }
            if !any_starting {
                self.tick_bus_off_recovery(1);
                return;
            }
            self.bus_idle = false;
            self.rx_buffer.clear();
        }

        // 4. Coleta o bit TX de cada nó ativo neste ciclo
        let mut tx_outputs = vec![1u8; self.nodes.len()];
        for (i, node) in self.nodes.iter().enumerate() {
            if node.state == ErrorState::BusOff {
                tx_outputs[i] = 1; // Nó em Bus-Off fica eletricamente desconectado (recessivo)
                continue;
            }

            match &node.behavior {
                NodeBehavior::Standard => {
                    if let Some(bits) = &node.current_tx_bits {
                        if node.tx_bit_pos < bits.len() {
                            tx_outputs[i] = bits[node.tx_bit_pos];
                        }
                    }
                }
                NodeBehavior::BusOffAttacker {
                    target_id,
                    inject_from_bit,
                    inject_count,
                } => {
                    // O atacante escuta o rx_buffer; se o ID alvo venceu a arbitragem, injeta 0s!
                    let current_pos = self.rx_buffer.len();
                    if current_pos >= *inject_from_bit
                        && current_pos < (*inject_from_bit + *inject_count)
                    {
                        if Self::matches_target_id(&self.rx_buffer, *target_id) {
                            tx_outputs[i] = 0; // Força bit dominante no barramento
                        }
                    }
                }
            }
        }

        // 5. Calcula o nível lógico do barramento: WIRED-AND
        let mut bus_bit: u8 = 1;
        for &tx in &tx_outputs {
            bus_bit &= tx;
        }

        // Simula o ACK Slot: se algum nó receptor saudável já leu até o CRC Delimiter,
        // ele puxa o ACK Slot para dominante (0)
        let is_ack_slot = self.nodes.iter().any(|n| {
            if let Some(bits) = &n.current_tx_bits {
                // O ACK slot fica exatamente em bits.len() - 9 (antes de ACK Delim + 7 EOF)
                n.tx_bit_pos == bits.len().saturating_sub(9)
            } else {
                false
            }
        });

        let has_healthy_receiver = self
            .nodes
            .iter()
            .any(|n| n.current_tx_bits.is_none() && n.state != ErrorState::BusOff);

        if is_ack_slot && has_healthy_receiver {
            bus_bit = 0;
        }

        self.rx_buffer.push(bus_bit);
        self.tick_bus_off_recovery(bus_bit);

        // 6. Avalia arbitragem, Bit Errors e progresso de cada nó transmissor
        let mut frame_completed_by: Option<usize> = None;
        let mut error_triggered = false;

        for (i, node) in self.nodes.iter_mut().enumerate() {
            if node.current_tx_bits.is_none() || node.state == ErrorState::BusOff {
                continue;
            }

            let bits_len = node.current_tx_bits.as_ref().unwrap().len();
            let pos = node.tx_bit_pos;
            let sent_bit = tx_outputs[i];

            // Rastreia bits reais (excluindo stuff bits) para saber quando a arbitragem termina
            let is_stuff_bit = node.same_bit_streak == 5;
            if is_stuff_bit {
                node.same_bit_streak = 1;
                node.last_tx_bit = sent_bit;
            } else {
                node.unstuffed_count_in_tx += 1;
                if sent_bit == node.last_tx_bit {
                    node.same_bit_streak += 1;
                } else {
                    node.last_tx_bit = sent_bit;
                    node.same_bit_streak = 1;
                }
            }

            // Campo de arbitragem vai do SOF (bit 1) até RTR (bit 13 sem stuffing)
            let in_arbitration = node.unstuffed_count_in_tx <= 13;

            if in_arbitration {
                if sent_bit == 1 && bus_bit == 0 {
                    // Perdeu arbitragem de forma limpa: recua e mantém quadro na fila
                    node.current_tx_bits = None;
                    self.events.push(BusEvent::ArbitrationLost {
                        loser_node: node.name.clone(),
                        bit_index: pos,
                    });
                    continue;
                }
            } else if !is_ack_slot && pos < bits_len.saturating_sub(10) && sent_bit != bus_bit {
                // BIT ERROR fora da arbitragem e fora do ACK Slot!
                node.tec += 8;
                let new_tec = node.tec;
                node.update_error_state(&mut self.events);
                let new_state = node.state;

                self.events.push(BusEvent::BitError {
                    node: node.name.clone(),
                    bit_index: pos,
                    expected: sent_bit,
                    observed: bus_bit,
                    new_tec,
                    new_state,
                });

                // Se o nó ainda estiver ErrorActive, injeta Active Error Frame (6 bits dominantes)
                if new_state == ErrorState::ErrorActive {
                    self.error_flag_bits_left = 6;
                    error_triggered = true;
                } else if new_state == ErrorState::ErrorPassive {
                    // Em ErrorPassive, transmite 6 bits recessivos (não corrompe o barramento)
                    // e reinicia sua tentativa na próxima janela livre
                    node.current_tx_bits = None;
                    self.intermission_bits_left = 11;
                    error_triggered = true;
                } else {
                    // Entrou em Bus-Off
                    self.intermission_bits_left = 3;
                    error_triggered = true;
                }
                break;
            }

            // Avança para o próximo bit
            node.tx_bit_pos += 1;
            if node.tx_bit_pos >= bits_len {
                frame_completed_by = Some(i);
            }
        }

        if error_triggered {
            // Aborta transmissões em andamento no barramento
            for node in &mut self.nodes {
                if node.state != ErrorState::BusOff {
                    node.current_tx_bits = None;
                }
            }
            return;
        }

        // 7. Entrega quadro concluído com sucesso a todos os receptores
        if let Some(winner_idx) = frame_completed_by {
            let completed_frame = self.nodes[winner_idx].tx_queue.pop_front().unwrap();
            self.nodes[winner_idx].current_tx_bits = None;
            // Transmissão bem-sucedida decrementa TEC em 1 (até 0)
            if self.nodes[winner_idx].tec > 0 {
                self.nodes[winner_idx].tec -= 1;
            }

            let winner_name = self.nodes[winner_idx].name.clone();
            self.events.push(BusEvent::FrameTransmitted {
                tx_node: winner_name,
                frame: completed_frame.clone(),
            });

            // Entrega cópia aos nós receptores
            for (i, node) in self.nodes.iter_mut().enumerate() {
                if i != winner_idx && node.state != ErrorState::BusOff {
                    if let NodeBehavior::Standard = node.behavior {
                        node.rx_queue.push_back(completed_frame.clone());
                        if node.rec > 0 {
                            node.rec -= 1;
                        }
                    }
                }
            }

            // Aguarda 3 bits de Intermission (IFS) antes do próximo quadro
            self.intermission_bits_left = 3;
        }
    }

    /// Executa N passos de bit
    pub fn run_bits(&mut self, count: usize) {
        for _ in 0..count {
            self.step_bit();
        }
    }

    /// Verifica se os primeiros bits do rx_buffer correspondem ao ID alvo (considerando stuffing)
    fn matches_target_id(rx_bits: &[u8], target_id: u16) -> bool {
        if rx_bits.len() < 13 || rx_bits[0] != 0 {
            return false;
        }
        // Remove stuffing apenas dos primeiros 12 bits lógicos (SOF + 11-bit ID)
        let mut unstuffed = Vec::with_capacity(12);
        let mut last = 2u8;
        let mut streak = 0u8;
        let mut skip_next = false;

        for &b in rx_bits {
            if skip_next {
                skip_next = false;
                last = b;
                streak = 1;
                continue;
            }
            unstuffed.push(b);
            if b == last {
                streak += 1;
                if streak == 5 {
                    skip_next = true;
                }
            } else {
                last = b;
                streak = 1;
            }
            if unstuffed.len() == 12 {
                break;
            }
        }

        if unstuffed.len() < 12 {
            return false;
        }

        let mut decoded_id: u16 = 0;
        for i in 0..11 {
            decoded_id = (decoded_id << 1) | (unstuffed[1 + i] as u16);
        }
        decoded_id == target_id
    }

    /// Monitora a condição de recuperação de Bus-Off (128 ocorrências de 11 bits recessivos)
    fn tick_bus_off_recovery(&mut self, bus_bit: u8) {
        for node in &mut self.nodes {
            if node.state == ErrorState::BusOff {
                if bus_bit == 1 {
                    node.recessive_streak += 1;
                    if node.recessive_streak == 11 {
                        node.bus_off_recovery_sequences += 1;
                        node.recessive_streak = 0;
                        if node.bus_off_recovery_sequences >= 128 {
                            node.tec = 0;
                            node.rec = 0;
                            node.bus_off_recovery_sequences = 0;
                            node.state = ErrorState::ErrorActive;
                            self.events.push(BusEvent::NodeRecoveredBusOff {
                                node: node.name.clone(),
                            });
                        }
                    }
                } else {
                    node.recessive_streak = 0;
                }
            }
        }
    }
}

impl Default for VirtualCanBus {
    fn default() -> Self {
        Self::new()
    }
}
