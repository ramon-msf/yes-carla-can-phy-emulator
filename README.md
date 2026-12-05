# Yes, CARLA CAN — ISO 11898-1 Physical Layer & Fault Confinement Extension

**Yes, CARLA CAN** is an automotive cybersecurity experimentation platform that extends the [CARLA](https://carla.org/) driving simulator with a virtual [CAN bus](https://en.wikipedia.org/wiki/CAN_bus). This extended repository introduces a **bit-level ISO 11898-1 CAN physical and lower data-link layer emulator** written in Rust (`phy-emulator/`) alongside a **Fault-Confinement Physical Layer Intrusion Detection System** (`defense/phy_error_detector.py`).

It enables realistic physical-layer attack and defense experiments—such as silent *Bus-Off* attacks, dominant bit-error injection, and *wired-AND* in-band collisions—against a simulated vehicle network without any dedicated hardware or modifications to the CARLA engine.

> **Upstream Note:** The original documentation, installation guides, and baseline experiments of **Yes, CARLA CAN** (accepted at SBRC 2026) are preserved in [`docs/README_UPSTREAM.md`](docs/README_UPSTREAM.md).

---

## Architecture Overview

The baseline platform architecture and its hybrid physical-layer extension are illustrated below:

<p align="center">
  <img src="images/yes-we-can-architecture.png" alt="Yes, CARLA CAN — baseline architecture overview">
</p>

Because the standard Linux SocketCAN subsystem (`vcan0` / `vcan1`) exchanges abstract logical frames (`struct can_frame`), it omits physical signaling mechanics defined by **ISO 11898-1**, including bit-by-bit *wired-AND* arbitration, dynamic *bit stuffing*, `CRC-15` calculation, and fault confinement state machines (`TEC`/`REC` $\rightarrow$ `Error Active`, `Error Passive`, and `Bus-Off`).

To bridge this gap, the **`can_phy_bridge`** co-processor intercepts traffic between the vehicle network (`vcan0`) and the attack/control interface (`vcan1`):

```text
[CARLA + can_network.py] <---> vcan0 <---> [can_phy_bridge (Rust)] <---> vcan1 <--- [Attacker / Control]
                                 |                   |
                                 v                   +--> ID == 0x7FF: Physical Control Plane (Out-of-Band)
                      [phy_error_detector.py]        +--> ID != 0x7FF: Data Plane (Wired-AND Arbitration)
                           (--export2csv)
```

The platform is composed of the following modules:

- **Physical Layer Emulator & SocketCAN Bridge (`phy-emulator/`, Rust)** — serializes frames into ISO 11898-1 bitstreams (`SOF`, 11-bit ID, `DLC`, Payload, `CRC-15`, stuff bits, `EOF`), arbitrates simultaneous transmissions via *wired-AND* logic, injects targeted dominant bit errors, tracks `TEC`/`REC` counters, and emits standard SocketCAN error frames (`CAN_ERR_FLAG`).
- **Physical Layer Intrusion Detection System (`defense/phy_error_detector.py`)** — monitors `vcan0` in real time for physical bit-error bursts, collision bit positions, `TEC` fault-confinement transitions (`Error Active` $\rightarrow$ `Error Passive` $\rightarrow$ `Bus-Off`), and periodic DBC silence timeouts (*Silence Timeout*), exporting telemetry metrics to CSV.
- **Virtual CAN Buses (`vcan0` & `vcan1`)** — kernel-level virtual interfaces isolated from kernel-level `cangw` forwarding (`cangw -F`) so that all cross-bus traffic undergoes physical-layer arbitration.
- **CAN DBC Network Configuration (`data/carla.dbc`)** — defines message IDs, signal encoding, and transmission periods (`GenMsgCycleTime`) used across the vehicle nodes and the physical IDS.
- **CARLA Client & Vehicle Controls (`CARLA_client_module.py`, `vehicle_controls_module.py`, `can_network/network.py`)** — spawns the ego vehicle and sensors in CARLA 0.9.15 and handles non-blocking SocketCAN I/O resilient to physical error frames.
- **Cyberattacks & Baseline IDS (`cyberattacks_module.py`, `intrusion_detection_module.py`)** — executes native spoofing, fuzzy, and DoS attacks (now subject to physical-layer arbitration on `vcan1`) alongside statistical timing detection.

---

## Interface Mapping and Reserved Signals

To separate normal vehicle traffic, in-band attacks, out-of-band physical fault injection, and diagnostic telemetry without altering the `struct can_frame` ABI, the bridge enforces the following channel and identifier mapping:

| Channel / CAN ID | Direction | Plane / Role | Payload / Frame Specification |
| :--- | :--- | :--- | :--- |
| **`vcan0`** | Bidirectional | Main Vehicle Bus | Periodic DBC traffic (`0x600`–`0x60D`), physical *Error Frames*, and diagnostic telemetry. |
| **`vcan1` (`ID != 0x7FF`)** | `vcan1` $\rightarrow$ `vcan0` | In-Band Attack Data Plane | Standard CAN frames from `cyberattacks_module.py`. Contends bit-by-bit via *wired-AND* arbitration before reaching `vcan0`. |
| **`vcan1` (`ID == 0x7FF`)** | `vcan1` $\rightarrow$ Bridge | Out-of-Band Physical Control | 5-byte fault-injection command: `[enable, target_id_hi, target_id_lo, start_bit, bit_count]`. Consumed internally by the bridge without leaking onto `vcan0`. |
| **`vcan0` (`ID == 0x7FE`)** | Bridge $\rightarrow$ IDS | Physical Diagnostic Telemetry | 4-byte state snapshot: `[event_type, bit_position, tec_value, is_error_passive]`. |
| **`vcan0` (`CAN_ERR_FLAG`)** | Bridge $\rightarrow$ IDS | Standard SocketCAN Error Frames | `0x2000000C` (Bit/Protocol Error), `0x20000040` (Controller *Bus-Off*), `0x20000100` (Controller Restarted after $128 \times 11$ recessive bits). |

---

## Repository Organization

```text
yes-carla-can/
│
├── 0_install_dependencies.sh       # Installs system, Conda, and CARLA 0.9.15 dependencies
├── 1_up_environment.sh             # Sets up vcan interfaces, CARLA server, and core modules
├── 2_down_environment.sh           # Cleanly stops all simulation processes and vcan interfaces
│
├── CARLA_client_module.py          # Connects to CARLA, spawns ego vehicle and sensors
├── vehicle_controls_module.py      # Translates keyboard inputs into CAN frames on vcan0
├── cyberattacks_module.py          # CLI entry point for injecting attack traffic onto vcan1/vcan0
├── intrusion_detection_module.py   # CLI entry point for statistical timing IDS
│
├── phy-emulator/                   # Rust ISO 11898-1 physical layer emulator & SocketCAN bridge
│   ├── Cargo.toml                  #   Rust crate manifest and dependencies
│   ├── Cargo.lock                  #   Pinned dependency versions for reproducible builds
│   ├── src/
│   │   ├── lib.rs                  #   Library exports
│   │   ├── frame_codec.rs          #   ISO 11898-1 bitstream serializer, CRC-15, and bit stuffing
│   │   ├── virtual_bus.rs          #   Wired-AND arbitration, fault injection, TEC/REC state machine
│   │   ├── socketcan_raw.rs        #   Raw Linux SocketCAN FFI bindings (CAN_RAW_ERR_FILTER)
│   │   └── bin/
│   │       ├── can_phy_bridge.rs   #   Real-time physical bridge binary (vcan0 <-> vcan1)
│   │       └── inspect_phy_frame.rs#   Static and --live physical bitstream anatomy inspector
│   └── examples/
│       ├── inspect_frame.rs        #   Standalone bitstream encoding example
│       └── simulate_bus_off.rs     #   Standalone TEC escalation & Bus-Off simulation example
│
├── defense/                        # Intrusion Detection System implementations
│   ├── phy_error_detector.py       #   Physical-layer fault-confinement IDS (--export2csv)
│   └── id_time_intrusion_detection.py # Statistical inter-arrival time detector
│
├── attacks/                        # Native CAN attack implementations
│   ├── denial_of_service.py        #   DoS flooding attack
│   └── reverse_engineering.py      #   Feature spoofing via reverse-engineered CAN IDs
│
├── can_network/                    # CAN network abstraction layer
│   ├── dbc.py                      #   DBC loading, validation, and message definitions
│   └── network.py                  #   Non-blocking SocketCAN interface resilient to error frames
│
├── gui/                            # Graphical interface components (HUD, camera, Dash display)
├── sensors/                        # CARLA sensor wrappers (collision, GNSS, IMU, lane, radar)
├── data/                           # DBC schema (carla.dbc) and traffic log parsers
├── tests/                          # Automated unit test suite (pytest)
├── docs/                           # Extended documentation and upstream README
├── images/                         # Architecture and demonstration figures
└── carla-0-9-15/                   # CARLA 0.9.15 simulator installation
```

---

## README Structure

This README is organized as follows:

- [**Considered Badges**](#considered-badges): evaluation criteria targeted by this artifact.
- [**Basic Information & Dependencies**](#basic-information--dependencies): hardware, OS, Python, and Rust toolchain requirements.
- [**Installation**](#installation): setting up the baseline environment and compiling the Rust physical emulator.
- [**How to Run**](#how-to-run): step-by-step instructions to start the virtual buses, physical bridge, CARLA simulator, and physical IDS.
- [**Validation Tools and Experiments**](#validation-tools-and-experiments): live bitstream inspection, silent *Bus-Off* injection, in-band collisions, and unit tests.
- [**Credits and License**](#credits-and-license): upstream acknowledgments, academic citations, and MIT license.

---

## Considered Badges

The targeted artifact evaluation badges are: **Available**, **Functional**, **Sustainable**, and **Reproducible**.

---

## Basic Information & Dependencies

### Hardware & Operating System

| Component | Tested Specification |
| :--- | :--- |
| **OS** | Ubuntu 22.04 LTS / Debian GNU/Linux 13 (Trixie) |
| **CPU / RAM** | Intel Core i5-1135G7 (4C/8T) / 16 GB RAM |
| **GPU** | Vulkan-capable GPU (Intel Iris Xe integrated or NVIDIA discrete GPU) |
| **Storage** | $\ge 27\text{ GB}$ free (CARLA 0.9.15 requires ~27 GB; Rust + Python modules require ~150 MB) |

### Software Dependencies

| Dependency | Version | Purpose |
| :--- | :--- | :--- |
| **Rust / Cargo** | $\ge 1.75$ (`rustc`, `cargo`) | Compiles `can_phy_bridge` and `inspect_phy_frame` in `phy-emulator/` |
| **conda / Miniconda** | any | Manages the `n4s_env` Python 3.9 environment |
| **CARLA** | 0.9.15 | Autonomous driving simulator server and Python API (`carla`) |
| **cantools / python-can** | see `requirements.txt` | DBC parsing and SocketCAN communication |
| **can-utils** | Linux package | `vcan` kernel module, `candump`, `cansend`, and `cangw` |
| **libvulkan1 / mesa-vulkan-drivers** | Linux packages | Vulkan runtime required by CARLA Unreal Engine 4 |

---

## Installation

### 1. Install System, Python, and CARLA Dependencies

If this is a fresh setup, run the baseline installation script once to install `can-utils`, Vulkan libraries, Miniconda (`n4s_env` with Python 3.9), Python packages, and CARLA 0.9.15:

```bash
./0_install_dependencies.sh
```

### 2. Build the Rust Physical Layer Emulator

Compile the physical bridge (`can_phy_bridge`) and frame inspector (`inspect_phy_frame`) in release mode:

```bash
cd phy-emulator
cargo build --release
cd ..
```

The compiled binaries will be available at:
- `./phy-emulator/target/release/can_phy_bridge`
- `./phy-emulator/target/release/inspect_phy_frame`

---

## How to Run

### Step 1: Configure Virtual SocketCAN Interfaces

Load the `vcan` kernel module, bring up `vcan0` and `vcan1`, and flush any kernel-level `cangw` forwarding rules so that traffic between `vcan1` and `vcan0` is exclusively arbitrated by the physical bridge:

```bash
sudo modprobe vcan
sudo ip link add dev vcan0 type vcan 2>/dev/null || true
sudo ip link add dev vcan1 type vcan 2>/dev/null || true
sudo ip link set up vcan0
sudo ip link set up vcan1
sudo cangw -F
```

### Step 2: Launch the Integrated Environment (3 Terminals)

Open three terminals in the root directory of `yes-carla-can`:

- **Terminal 1 — Physical Layer Bridge (`500 kbps`):**
  ```bash
  ./phy-emulator/target/release/can_phy_bridge vcan0 vcan1 500000
  ```

- **Terminal 2 — CARLA Simulator & Vehicle Client:**
  ```bash
  ./1_up_environment.sh
  ```
  *(Alternatively, to launch the CARLA server and client manually inside `n4s_env`:)*
  ```bash
  ./carla-0-9-15/CarlaUE4.sh -RenderOffScreen -quality_level=Low &
  conda run --no-capture-output -n n4s_env python3 CARLA_client_module.py
  ```

- **Terminal 3 — Physical Layer Intrusion Detection System (`phy_error_detector.py`):**
  ```bash
  conda run --no-capture-output -n n4s_env python3 defense/phy_error_detector.py --export2csv
  ```
  Metrics and anomaly alerts are displayed in real time and saved under `logs/phy_ids_metrics_<timestamp>.csv`.

### Step 3: Clean Teardown

When finished, stop the bridge (`Ctrl+C` in Terminals 1 and 3) and tear down the CARLA environment cleanly:

```bash
./2_down_environment.sh
```

---

## Validation Tools and Experiments

### Experiment #1 — Static and Live Physical Bitstream Inspection

Use `inspect_phy_frame` to decode the exact ISO 11898-1 bit-level structure (`SOF`, arbitration bits, dynamic `stuff bits`, `CRC-15`, `CRC delimiter`, `ACK`, and `EOF`) of any CAN frame, either statically or by sniffing live traffic on `vcan0`:

```bash
# Static inspection of a THROTTLE frame (ID 0x600, payload 80 00 00 00)
./phy-emulator/target/release/inspect_phy_frame 0x600 80 00 00 00

# Live inspection of frames matching ID 0x600 on vcan0
./phy-emulator/target/release/inspect_phy_frame --live vcan0 0x600
```

### Experiment #2 — Silent *Bus-Off* Attack via Physical Fault Injection (`0x7FF`)

Unlike conventional spoofing attacks that transmit forged CAN IDs, a physical *Bus-Off* attack injects dominant bits (`0`) over recessive bits (`1`) transmitted by a victim ECU (e.g., `THROTTLE` on ID `0x600`), forcing the victim's Transmit Error Counter (`TEC`) past $127$ (`Error Passive`) and above $255$ (`Bus-Off`).

Send an out-of-band fault-injection command on `vcan1` using reserved ID `0x7FF`:

```bash
# Enable=0x01, Target ID=0x0600 (06 00), Start Bit=16 (0x10), Bit Count=16 (0x10)
cansend vcan1 7FF#01.06.00.10.10
```

**Expected behavior:**
1. **`can_phy_bridge` (Terminal 1):** Detects dominant-over-recessive collisions on ID `0x600`, increments `TEC` by $+8$ per error, emits SocketCAN `CAN_ERR_FLAG` frames (`0x2000000C` $\rightarrow$ `0x20000040`), and transitions the victim node into `Bus-Off` before scheduling recovery after $128 \times 11$ recessive bits (`0x20000100`).
2. **`phy_error_detector.py` (Terminal 3):** Flags the physical bit-error burst, records the exact collision bit offset, logs the `TEC` escalation to `Bus-Off`, and raises a **Silence Timeout** alert for `0x600` while the victim ECU is disconnected from the bus.

To disable fault injection and restore normal operation:

```bash
cansend vcan1 7FF#00.06.00.00.00
```

### Experiment #3 — In-Band Spoofing & *Wired-AND* Arbitration (`vcan1` $\rightarrow$ `vcan0`)

Execute native attacks from `cyberattacks_module.py` targeting `vcan1` (or bridged through `can_phy_bridge`) to observe bit-level priority arbitration against legitimate CARLA vehicle frames:

```bash
# Hand brake spoofing attack (ID 0x604)
conda run --no-capture-output -n n4s_env python3 cyberattacks_module.py --feature hand_brake --period 0.001

# Fuzzy attack across random CAN IDs
conda run --no-capture-output -n n4s_env python3 cyberattacks_module.py --feature fuzzy --period 0.05
```

### Experiment #4 — Automated Unit Tests (Rust & Python)

Run both the Rust physical-layer unit tests (`frame_codec`, `virtual_bus`, `TEC`/`REC` state transitions) and the Python DBC/encoding test suite:

```bash
# 1. Rust physical layer tests
cd phy-emulator && cargo test && cd ..

# 2. Python DBC & encoding tests
conda run --no-capture-output -n n4s_env python3 -m pytest tests/ -v
```

---

## Credits and License

### Credits & Upstream Attribution

- **Base Platform (*Yes, CARLA CAN*):** Originally created by **Luigi Luz** and collaborators, accepted at the *Salão de Ferramentas* of the *Simpósio Brasileiro de Redes de Computadores e Sistemas Distribuídos (SBRC) 2026*. Full upstream documentation is available in [`docs/README_UPSTREAM.md`](docs/README_UPSTREAM.md).
- **ISO 11898-1 Physical Layer Emulator & Physical IDS Extension:** Developed as a research extension to enable bit-accurate physical-layer fault confinement, *Bus-Off* attack emulation, and physical-layer intrusion detection on top of *Yes, CARLA CAN*.

### License

This project is licensed under the **MIT License**.

```text
MIT License

Copyright (c) 2025 Luigi Luz (Yes, CARLA CAN)
Copyright (c) 2026 Physical Layer & IDS Extension Contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
---

## Ataque *Bus-Off* na Camada Física (ISO 11898-1)

Esta seção documenta o embasamento teórico, as adaptações arquiteturais realizadas no ambiente **Yes, CARLA CAN**, o procedimento passo a passo para reprodução controlada do ataque *Bus-Off* silencioso (*out-of-band*) e os comportamentos observáveis no barramento, no simulador veicular e no sistema de detecção de intrusão (IDS).

---

### 1. Conceito e Fundamentação Bibliográfica

Diferentemente de ataques lógicos tradicionais (*spoofing*, *fuzzing* ou inundação DoS), o **ataque *Bus-Off*** explora diretamente o mecanismo determinístico de confinamento de falhas especificado na norma **ISO 11898-1** para desconectar eletricamente uma Unidade de Controle Eletrônico (ECU) legítima sem necessidade de injetar quadros forjados completos.

> **Referência Principal:**  
> CHO, Kyong-Tak; SHIN, Kang G. *Error Handling of In-vehicle Networks Makes Them Vulnerable*. In: **Proceedings of the 2016 ACM SIGSAC Conference on Computer and Communications Security (CCS '16)**. Vienna, Austria: ACM, 2016. p. 1044–1055. DOI: `10.1145/2976749.2978302`.

#### Mecanismo Físico (*Wired-AND* e Confinamento de Falhas)
1. **Dominância Elétrica:** Na camada física CAN, o barramento opera em lógica *wired-AND*, onde o bit **Dominante (`0`)** prevalece sobre o bit **Recessivo (`1`)**.
2. **Detecção de *Bit Error*:** Todo nó transmissor monitora o estado elétrico do barramento enquanto envia cada bit. Se uma ECU transmite um bit recessivo (`1`) após a fase de arbitragem (nos campos *Control*, *Data* ou *CRC*), mas lê um bit dominante (`0`), ela detecta um **Bit Error** e incrementa seu Contador de Erros de Transmissão em 8 unidades (`TEC += 8`).
3. **Escalada de Estados ISO 11898-1:**
   * **`Error Active` (`TEC <= 127`):** Estado normal; ao detectar erro, a ECU transmite uma *Active Error Flag* (6 bits dominantes) e retransmite o quadro.
   * **`Error Passive` (`128 <= TEC <= 255`):** Após 16 colisões consecutivas, a ECU passa a emitir *Passive Error Flags* (6 bits recessivos), perdendo a capacidade de interromper o barramento.
   * **`Bus-Off` (`TEC > 255`):** Após 32 colisões consecutivas, o controlador CAN isola-se elétrica e logicamente do barramento, cessando toda transmissão e recepção de mensagens.
4. **Recuperação Normativa:** Conforme a ISO 11898-1, uma ECU em estado *Bus-Off* só retorna ao estado `Error Active` (`TEC = 0`) após observar **128 ocorrências de 11 bits recessivos consecutivos** no barramento, condicionadas à cessação da interferência física.

---

### 2. Adaptações Realizadas no Código do *Yes, CARLA CAN*

Como o driver virtual `vcan` do kernel Linux opera exclusivamente no nível lógico de quadros (abstraindo bits individuais, *bit stuffing*, `CRC-15` e contadores `TEC`/`REC`), foram implementadas duas extensões integradas para viabilizar a reprodução fiel do fenômeno físico e seu impacto no simulador CARLA:

#### A. Ponte de Camada Física e Plano de Controle *Out-of-Band* (`phy-emulator/src/bin/can_phy_bridge.rs`)
* **Emulação Bit a Bit (`vcan0` $\leftrightarrow$ `vcan1`):** A ponte serializa os quadros de controle do veículo (`0x600`–`0x60F`) segundo o enquadramento físico ISO 11898-1 e executa a arbitragem *wired-AND* em tempo real.
* **Gatilho de Injeção Física (`ATTACK_CTRL_ID = 0x7FF`):** Como o SocketCAN não permite que processos de usuário transmitam pulsos dominantes parciais no meio de um quadro de outra ECU, o ID `0x7FF` em `vcan1` atua como plano de controle *out-of-band* para configurar o circuito virtual de interferência (`NodeBehavior::BusOffAttacker`), sem vazar quadros de dados para `vcan0`.
* **Persistência de Estado e Proteção de Memória:** Enquanto o gatilho `0x7FF` permanece armado (`enable = 1`) e a ECU atinge `Bus-Off`, a ponte mantém o estado de isolamento (`vehicle_in_bus_off`) e bloqueia a auto-recuperação prematura até o desarme explícito (`enable = 0`). Além disso, orçamentos de leitura (`read_budget`) e filtro de faixa de IDs evitam saturação de fila por rajadas de telemetria de sensores.

#### B. Consciência de Estado *Bus-Off* no Controlador CAN (`can_network/network.py`)
* **Modelagem da ECU Central de Controle:** No *Yes, CARLA CAN*, o módulo `vehicle_controls_module.py` concentra os sinais de condução (`THROTTLE`, `STEER`, `BRAKE`, `HAND_BRAKE`, `REVERSE`, `GEAR`, etc.) em uma única instância de `CAN_Network`, representando uma **ECU Central de Chassi / Gateway**.
* **Reação aos *Error Frames* SocketCAN:** O método `recv_msg()` foi estendido para interpretar quadros de erro nativos (`is_error_frame = True`):
  * Ao receber `CAN_ERR_BUSOFF` (`0x00000040`), o controlador ativa `self.bus_off = True` e reinicia `self.recvd_controls = carla.VehicleControl()` para o estado neutro.
  * Ao receber `CAN_ERR_RESTARTED` (`0x00000100`), o controlador restaura `self.bus_off = False`, retomando a operação normal.
* **Isolamento Genérico de Transmissão (`_safe_send`):** Todos os métodos `send_*` (atuadores e sensores) foram roteados por `_safe_send()`, garantindo que qualquer tentativa de transmissão seja bloqueada enquanto `self.bus_off` estiver ativo, além de drenar filas pendentes em nós puramente transmissores (`_drain_sender_rx_queue`).

---

### 3. Implementação e Anatomia do Comando de Ataque

O ataque *out-of-band* é controlado por meio de um quadro de 5 bytes enviado para `vcan1` com ID `0x7FF`:

```text
cansend vcan1 7FF#<ENABLE>.<TARGET_ID_HI>.<TARGET_ID_LO>.<START_BIT>.<BIT_COUNT>
```

| Campo | Tamanho | Exemplo (`7FF#01.06.00.10.10`) | Descrição Técnica |
| :--- | :--- | :--- | :--- |
| **`CAN ID`** | 11 bits | `0x7FF` | Canal de controle *out-of-band* interceptado pela `can_phy_bridge`. |
| **`Byte 0`** | 1 byte | `0x01` / `0x00` | `0x01` **arma** o detector/jammer físico; `0x00` **desarma** e libera a recuperação. |
| **`Bytes 1–2`** | 2 bytes | `0x06 0x00` | ID da mensagem da ECU vítima em *big-endian* (`0x0600` = `THROTTLE` no `carla.dbc`). |
| **`Byte 3`** | 1 byte | `0x10` (`16`) | Posição inicial do bit (`start_bit`) no quadro serializado após a arbitragem. |
| **`Byte 4`** | 1 byte | `0x10` (`16`) | Janela de bits consecutivos (`bit_count`) forçados para nível dominante (`0`). |

> **Nota:** Como quadros CAN não possuem endereço de origem, o atacante sincroniza o pulso dominante pelo **ID da mensagem (`0x0600`)**. Ao corromper repetidamente esse quadro, toda a ECU transmissora (`CARLA_Vehicle_ECU` / `vehicle_controls_module.py`) sofre a escalada normativa de `TEC` até entrar em *Bus-Off*.

---

### 4. Como Executar o Experimento (Passo a Passo)

#### Pré-requisitos
Certifique-se de que o binário Rust esteja compilado e que não existam regras de roteamento direto do kernel entre `vcan0` e `vcan1`:
```bash
(cd phy-emulator && cargo build --release)
sudo cangw -F
```

#### Passo 1: Subir o Ambiente CARLA (Terminal 1)
Inicie o simulador e os clientes CAN do *Yes, CARLA CAN*:
```bash
./1_up_environment.sh
```
Aguarde a abertura da janela de controle do veículo (`vehicle_controls_module.py`) e pressione **`W`** para confirmar que o veículo acelera normalmente no CARLA.

#### Passo 2: Iniciar a Ponte de Camada Física (Terminal 2)
```bash
./phy-emulator/target/release/can_phy_bridge vcan0 vcan1 500000
```

#### Passo 3: Iniciar o IDS e o Monitoramento Bruto (Terminais 3 e 4)
```bash
# Terminal 3: IDS de Camada Física com exportação de métricas CSV
python3 defense/phy_error_detector.py --export2csv

# Terminal 4: Monitoramento SocketCAN exibindo Error Frames (-e)
candump -t d -e vcan0
```

#### Passo 4: Armar o Ataque *Bus-Off* contra `THROTTLE` (`0x600`) (Terminal 5)
Mantenha a tecla **`W`** pressionada na janela de controle do veículo e dispare o gatilho físico:
```bash
cansend vcan1 7FF#01.06.00.10.10
```

#### Passo 5: Desarmar o Ataque e Validar a Recuperação
Após observar o isolamento completo da ECU, desarme o ataque para permitir a contagem dos $128 \times 11$ bits recessivos:
```bash
cansend vcan1 7FF#00.00.00.00.00
```

---

### 5. O Que Observar Durante o Experimento

| Componente | Comportamento Sob Ataque (`7FF#01.06.00.10.10`) | Comportamento Após Desarme (`7FF#00.00.00.00.00`) |
| :--- | :--- | :--- |
| **`can_phy_bridge` (Rust)** | Exibe 32 eventos `[PHY-ERR] BitError` com `TEC` subindo de `8` até `256`, seguidos de `[PHY-CRIT] CARLA_Vehicle_ECU entrou em BUS-OFF (TEC=256)!`. | Exibe `[PHY-CTRL] Modo de injeção DESARMADO` e `[PHY-INFO] CARLA_Vehicle_ECU recuperada de Bus-Off`. |
| **`candump -e vcan0`** | Registra a rajada de *Error Frames* `2000000C` (*Bit Error*) culminando em `20000040` (*Bus-Off*) e a **cessação imediata** dos quadros periódicos da ECU (`600#`–`607#`). | Emite o quadro `20000100` (*Controller Restarted*) e restaura o fluxo periódico normal dos quadros DBC. |
| **`phy_error_detector.py` (IDS)** | Dispara alertas de surto de falhas físicas indicando a posição exata do bit colidido, alerta crítico de estado `BUS-OFF` e alerta secundário de *Silence Timeout* para os IDs periódicos silenciados. | Registra a recuperação normativa da ECU e exporta toda a série temporal para `logs/phy_ids_metrics_*.csv`. |
| **Simulador CARLA** | Mesmo com a tecla `W` pressionada, o veículo **perde imediatamente a resposta aos comandos** (`throttle` e controles retornam ao neutro) devido ao isolamento elétrico do controlador CAN. | O veículo volta a responder imediatamente aos comandos de teclado no simulador. |