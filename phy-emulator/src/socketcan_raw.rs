use crate::frame_codec::CanLogicalFrame;
use std::ffi::CString;
use std::io;
use std::mem;
use std::os::unix::io::RawFd;

// Constantes do Kernel Linux (include/uapi/linux/can.h e can/error.h)
const PF_CAN: i32 = 29;
const AF_CAN: u16 = 29;
const SOCK_RAW: i32 = 3;
const CAN_RAW: i32 = 1;
const SIOCGIFINDEX: u64 = 0x8933;

pub const CAN_EFF_FLAG: u32 = 0x8000_0000;
pub const CAN_RTR_FLAG: u32 = 0x4000_0000;
pub const CAN_ERR_FLAG: u32 = 0x2000_0000;
pub const CAN_SFF_MASK: u32 = 0x0000_07FF;

// Classes de erro (can_id)
pub const CAN_ERR_TX_TIMEOUT: u32 = 0x0000_0001;
pub const CAN_ERR_CRTL: u32 = 0x0000_0004; // Erros de controlador (TEC/REC)
pub const CAN_ERR_PROT: u32 = 0x0000_0008; // Violações de protocolo (Bit error, Stuff error)
pub const CAN_ERR_BUSOFF: u32 = 0x0000_0040; // Nó entrou em Bus-Off
pub const CAN_ERR_RESTARTED: u32 = 0x0000_0100; // Nó recuperado de Bus-Off

// Detalhes em data[1] (CAN_ERR_CRTL)
pub const CAN_ERR_CRTL_TX_WARNING: u8 = 0x08;
pub const CAN_ERR_CRTL_TX_PASSIVE: u8 = 0x20;

// Detalhes em data[2] (CAN_ERR_PROT)
pub const CAN_ERR_PROT_BIT: u8 = 0x01;
pub const CAN_ERR_PROT_STUFF: u8 = 0x04;
pub const CAN_ERR_PROT_BIT0: u8 = 0x08; // Não conseguiu enviar dominante
pub const CAN_ERR_PROT_BIT1: u8 = 0x10; // Enviou recessivo (1), leu dominante (0)

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct RawCanFrame {
    pub can_id: u32,
    pub can_dlc: u8,
    pub __pad: u8,
    pub __res0: u8,
    pub __res1: u8,
    pub data: [u8; 8],
}

#[repr(C)]
struct SockAddrCan {
    can_family: u16,
    can_ifindex: i32,
    addr: [u8; 16],
}

#[repr(C)]
struct IfReq {
    ifr_name: [u8; 16],
    ifr_ifindex: i32,
    _pad: [u8; 20],
}

pub struct RawCanSocket {
    fd: RawFd,
    pub ifname: String,
}

impl RawCanSocket {
    pub fn open(ifname: &str) -> io::Result<Self> {
        let fd = unsafe { libc::socket(PF_CAN, SOCK_RAW | libc::SOCK_NONBLOCK, CAN_RAW) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }

        let c_ifname = CString::new(ifname)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "Nome de interface inválido"))?;

        let mut ifr: IfReq = unsafe { mem::zeroed() };
        let bytes = c_ifname.as_bytes_with_nul();
        if bytes.len() > 16 {
            unsafe { libc::close(fd) };
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Nome de interface muito longo"));
        }
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ifr.ifr_name.as_mut_ptr(), bytes.len());
            if libc::ioctl(fd, SIOCGIFINDEX, &mut ifr) < 0 {
                let err = io::Error::last_os_error();
                libc::close(fd);
                return Err(err);
            }
        }

        let mut addr: SockAddrCan = unsafe { mem::zeroed() };
        addr.can_family = AF_CAN;
        addr.can_ifindex = ifr.ifr_ifindex;

        let bind_res = unsafe {
            libc::bind(
                fd,
                &addr as *const SockAddrCan as *const libc::sockaddr,
                mem::size_of::<SockAddrCan>() as u32,
            )
        };

        if bind_res < 0 {
            let err = io::Error::last_os_error();
            unsafe { libc::close(fd) };
            return Err(err);
        }

        Ok(Self {
            fd,
            ifname: ifname.to_string(),
        })
    }

    /// Lê um quadro não-bloqueante. Retorna Ok(None) se não houver dados no buffer.
    pub fn try_read(&self) -> io::Result<Option<RawCanFrame>> {
        let mut frame: RawCanFrame = unsafe { mem::zeroed() };
        let n = unsafe {
            libc::read(
                self.fd,
                &mut frame as *mut RawCanFrame as *mut libc::c_void,
                mem::size_of::<RawCanFrame>(),
            )
        };

        if n < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::WouldBlock {
                return Ok(None);
            }
            return Err(err);
        }

        if n as usize == mem::size_of::<RawCanFrame>() {
            Ok(Some(frame))
        } else {
            Ok(None)
        }
    }

    pub fn write_raw(&self, frame: &RawCanFrame) -> io::Result<()> {
        let n = unsafe {
            libc::write(
                self.fd,
                frame as *const RawCanFrame as *const libc::c_void,
                mem::size_of::<RawCanFrame>(),
            )
        };
        if n < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    /// Converte um RawCanFrame do Linux para CanLogicalFrame do emulador (ignora Error Frames e Extended IDs)
    pub fn to_logical(raw: &RawCanFrame) -> Option<CanLogicalFrame> {
        if (raw.can_id & CAN_ERR_FLAG) != 0 || (raw.can_id & CAN_EFF_FLAG) != 0 {
            return None;
        }
        Some(CanLogicalFrame {
            id: (raw.can_id & CAN_SFF_MASK) as u16,
            rtr: (raw.can_id & CAN_RTR_FLAG) != 0,
            dlc: raw.can_dlc.min(8),
            data: raw.data,
        })
    }

    /// Constrói um Error Frame nativo do kernel Linux para Bit Error / Error Passive
    pub fn build_bit_error_frame(bit_pos: usize, tec: u16, is_passive: bool) -> RawCanFrame {
        let mut data = [0u8; 8];
        if is_passive {
            data[1] = CAN_ERR_CRTL_TX_PASSIVE;
        } else if tec >= 96 {
            data[1] = CAN_ERR_CRTL_TX_WARNING;
        }
        data[2] = CAN_ERR_PROT_BIT | CAN_ERR_PROT_BIT1;
        data[3] = (bit_pos & 0xFF) as u8; // Localização aproximada do bit
        data[6] = tec.min(255) as u8;     // TEC atual (padrão SocketCAN data[6])

        RawCanFrame {
            can_id: CAN_ERR_FLAG | CAN_ERR_PROT | CAN_ERR_CRTL,
            can_dlc: 8,
            __pad: 0,
            __res0: 0,
            __res1: 0,
            data,
        }
    }

    /// Constrói um Error Frame nativo indicando entrada em Bus-Off
    pub fn build_bus_off_frame() -> RawCanFrame {
        let mut data = [0u8; 8];
        data[6] = 255; // TEC saturado
        RawCanFrame {
            can_id: CAN_ERR_FLAG | CAN_ERR_BUSOFF,
            can_dlc: 8,
            __pad: 0,
            __res0: 0,
            __res1: 0,
            data,
        }
    }

    /// Constrói um Error Frame nativo indicando recuperação de Bus-Off
    pub fn build_restarted_frame() -> RawCanFrame {
        RawCanFrame {
            can_id: CAN_ERR_FLAG | CAN_ERR_RESTARTED,
            can_dlc: 8,
            __pad: 0,
            __res0: 0,
            __res1: 0,
            data: [0u8; 8],
        }
    }
}

impl Drop for RawCanSocket {
    fn drop(&mut self) {
        unsafe { libc::close(self.fd) };
    }
}
