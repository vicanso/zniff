//! L3 IPv4/IPv6 + L4 TCP/UDP/ICMP inspection and emission helpers built on `smoltcp::wire`.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use smoltcp::phy::ChecksumCapabilities;
use smoltcp::wire::{
    Icmpv4DstUnreachable, Icmpv4Packet, Icmpv4Repr, Icmpv6DstUnreachable, Icmpv6Packet, Icmpv6Repr,
    IpAddress, IpProtocol, IpVersion, Ipv4Packet, Ipv4Repr, Ipv6Packet, Ipv6Repr, TcpPacket,
    UdpPacket, UdpRepr,
};

/// 4-tuple identifying a TCP or UDP flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FlowTuple {
    pub src: SocketAddr,
    pub dst: SocketAddr,
}

/// Classification of an incoming L3 IP packet from TUN.
#[derive(Debug)]
pub enum InboundPacket<'a> {
    Tcp {
        tuple: FlowTuple,
        is_pure_syn: bool,
    },
    Udp {
        tuple: FlowTuple,
        payload: &'a [u8],
        ip_header_plus_8: Vec<u8>,
    },
    OtherIp,
}

/// Converts a `std::net::IpAddr` into `smoltcp::wire::IpAddress`.
pub fn to_smol_ip(ip: IpAddr) -> IpAddress {
    match ip {
        IpAddr::V4(v4) => IpAddress::Ipv4(v4),
        IpAddr::V6(v6) => IpAddress::Ipv6(v6),
    }
}

/// Converts a `smoltcp::wire::IpAddress` into `std::net::IpAddr`.
pub fn from_smol_ip(ip: IpAddress) -> IpAddr {
    match ip {
        IpAddress::Ipv4(v4) => IpAddr::V4(v4),
        IpAddress::Ipv6(v6) => IpAddr::V6(v6),
    }
}

/// Inspects an L3 IPv4 or IPv6 packet without modifying it.
pub fn inspect_ip_packet(raw: &[u8]) -> Option<InboundPacket<'_>> {
    let version = IpVersion::of_packet(raw).ok()?;
    match version {
        IpVersion::Ipv4 => inspect_ipv4(raw),
        IpVersion::Ipv6 => inspect_ipv6(raw),
    }
}

fn inspect_ipv4(raw: &[u8]) -> Option<InboundPacket<'_>> {
    let ip = Ipv4Packet::new_checked(raw).ok()?;
    let src_ip = IpAddr::V4(Ipv4Addr::from(ip.src_addr().octets()));
    let dst_ip = IpAddr::V4(Ipv4Addr::from(ip.dst_addr().octets()));
    let hdr_len = usize::from(ip.header_len());
    let total_len = usize::from(ip.total_len()).min(raw.len());
    if total_len < hdr_len {
        return None;
    }
    let payload = &raw[hdr_len..total_len];
    match ip.next_header() {
        IpProtocol::Tcp => {
            let tcp = TcpPacket::new_checked(payload).ok()?;
            let tuple = FlowTuple {
                src: SocketAddr::new(src_ip, tcp.src_port()),
                dst: SocketAddr::new(dst_ip, tcp.dst_port()),
            };
            Some(InboundPacket::Tcp {
                tuple,
                is_pure_syn: tcp.syn() && !tcp.ack() && !tcp.rst(),
            })
        }
        IpProtocol::Udp => {
            let udp = UdpPacket::new_checked(payload).ok()?;
            let udp_payload_len = usize::from(udp.len()).saturating_sub(8);
            if payload.len() < 8 + udp_payload_len {
                return None;
            }
            let tuple = FlowTuple {
                src: SocketAddr::new(src_ip, udp.src_port()),
                dst: SocketAddr::new(dst_ip, udp.dst_port()),
            };
            let icmp_tail_len = (hdr_len + 8).min(total_len);
            Some(InboundPacket::Udp {
                tuple,
                payload: &payload[8..8 + udp_payload_len],
                ip_header_plus_8: raw[..icmp_tail_len].to_vec(),
            })
        }
        _ => Some(InboundPacket::OtherIp),
    }
}

fn inspect_ipv6(raw: &[u8]) -> Option<InboundPacket<'_>> {
    let ip = Ipv6Packet::new_checked(raw).ok()?;
    let src_ip = IpAddr::V6(Ipv6Addr::from(ip.src_addr().octets()));
    let dst_ip = IpAddr::V6(Ipv6Addr::from(ip.dst_addr().octets()));
    let hdr_len = ip.header_len();
    let payload_len = usize::from(ip.payload_len());
    if raw.len() < hdr_len + payload_len {
        return None;
    }
    let payload = &raw[hdr_len..hdr_len + payload_len];
    match ip.next_header() {
        IpProtocol::Tcp => {
            let tcp = TcpPacket::new_checked(payload).ok()?;
            let tuple = FlowTuple {
                src: SocketAddr::new(src_ip, tcp.src_port()),
                dst: SocketAddr::new(dst_ip, tcp.dst_port()),
            };
            Some(InboundPacket::Tcp {
                tuple,
                is_pure_syn: tcp.syn() && !tcp.ack() && !tcp.rst(),
            })
        }
        IpProtocol::Udp => {
            let udp = UdpPacket::new_checked(payload).ok()?;
            let udp_payload_len = usize::from(udp.len()).saturating_sub(8);
            if payload.len() < 8 + udp_payload_len {
                return None;
            }
            let tuple = FlowTuple {
                src: SocketAddr::new(src_ip, udp.src_port()),
                dst: SocketAddr::new(dst_ip, udp.dst_port()),
            };
            let icmp_tail_len = (hdr_len + 8).min(raw.len());
            Some(InboundPacket::Udp {
                tuple,
                payload: &payload[8..8 + udp_payload_len],
                ip_header_plus_8: raw[..icmp_tail_len].to_vec(),
            })
        }
        _ => Some(InboundPacket::OtherIp),
    }
}

/// Encodes a complete L3 IPv4 or IPv6 UDP packet with valid IP and UDP checksums.
pub fn build_udp_ip_packet(src: SocketAddr, dst: SocketAddr, payload: &[u8]) -> Option<Vec<u8>> {
    let checksum = ChecksumCapabilities::default();
    let udp_repr = UdpRepr {
        src_port: src.port(),
        dst_port: dst.port(),
    };
    let udp_len = udp_repr.header_len() + payload.len();
    match (src.ip(), dst.ip()) {
        (IpAddr::V4(src_v4), IpAddr::V4(dst_v4)) => {
            let ip_repr = Ipv4Repr {
                src_addr: src_v4,
                dst_addr: dst_v4,
                next_header: IpProtocol::Udp,
                payload_len: udp_len,
                hop_limit: 64,
            };
            let mut buf = vec![0u8; ip_repr.buffer_len() + udp_len];
            let mut ip_pkt = Ipv4Packet::new_unchecked(&mut buf);
            ip_repr.emit(&mut ip_pkt, &checksum);
            let mut udp_pkt = UdpPacket::new_unchecked(&mut buf[ip_repr.buffer_len()..]);
            udp_repr.emit(
                &mut udp_pkt,
                &IpAddress::Ipv4(ip_repr.src_addr),
                &IpAddress::Ipv4(ip_repr.dst_addr),
                payload.len(),
                |dst_slice| dst_slice.copy_from_slice(payload),
                &checksum,
            );
            Some(buf)
        }
        (IpAddr::V6(src_v6), IpAddr::V6(dst_v6)) => {
            let ip_repr = Ipv6Repr {
                src_addr: src_v6,
                dst_addr: dst_v6,
                next_header: IpProtocol::Udp,
                payload_len: udp_len,
                hop_limit: 64,
            };
            let mut buf = vec![0u8; ip_repr.buffer_len() + udp_len];
            let mut ip_pkt = Ipv6Packet::new_unchecked(&mut buf);
            ip_repr.emit(&mut ip_pkt);
            let mut udp_pkt = UdpPacket::new_unchecked(&mut buf[ip_repr.buffer_len()..]);
            udp_repr.emit(
                &mut udp_pkt,
                &IpAddress::Ipv6(ip_repr.src_addr),
                &IpAddress::Ipv6(ip_repr.dst_addr),
                payload.len(),
                |dst_slice| dst_slice.copy_from_slice(payload),
                &checksum,
            );
            Some(buf)
        }
        _ => None,
    }
}

/// Builds an ICMP Port Unreachable packet in response to a dropped UDP packet (e.g., QUIC fallback).
pub fn build_icmp_port_unreachable(
    src_ip: IpAddr,
    dst_ip: IpAddr,
    orig_packet: &[u8],
) -> Option<Vec<u8>> {
    let checksum = ChecksumCapabilities::default();
    match (src_ip, dst_ip) {
        (IpAddr::V4(src_v4), IpAddr::V4(dst_v4)) => {
            let orig_pkt = Ipv4Packet::new_checked(orig_packet).ok()?;
            let orig_repr = Ipv4Repr::parse(&orig_pkt, &ChecksumCapabilities::ignored()).ok()?;
            let orig_hdr_len = usize::from(orig_pkt.header_len());
            let data_slice = orig_packet.get(orig_hdr_len..)?;
            let take = data_slice.len().min(orig_hdr_len + 8);
            let icmp_repr = Icmpv4Repr::DstUnreachable {
                reason: Icmpv4DstUnreachable::PortUnreachable,
                header: orig_repr,
                data: &data_slice[..take],
            };
            let ip_repr = Ipv4Repr {
                src_addr: src_v4,
                dst_addr: dst_v4,
                next_header: IpProtocol::Icmp,
                payload_len: icmp_repr.buffer_len(),
                hop_limit: 64,
            };
            let mut buf = vec![0u8; ip_repr.buffer_len() + icmp_repr.buffer_len()];
            let mut ip_pkt = Ipv4Packet::new_unchecked(&mut buf);
            ip_repr.emit(&mut ip_pkt, &checksum);
            let mut icmp_pkt = Icmpv4Packet::new_unchecked(&mut buf[ip_repr.buffer_len()..]);
            icmp_repr.emit(&mut icmp_pkt, &checksum);
            Some(buf)
        }
        (IpAddr::V6(src_v6), IpAddr::V6(dst_v6)) => {
            let orig_pkt = Ipv6Packet::new_checked(orig_packet).ok()?;
            let orig_repr = Ipv6Repr::parse(&orig_pkt).ok()?;
            let orig_hdr_len = orig_pkt.header_len();
            let data_slice = orig_packet.get(orig_hdr_len..)?;
            let take = data_slice.len().min(64);
            let icmp_repr = Icmpv6Repr::DstUnreachable {
                reason: Icmpv6DstUnreachable::PortUnreachable,
                header: orig_repr,
                data: &data_slice[..take],
            };
            let ip_repr = Ipv6Repr {
                src_addr: src_v6,
                dst_addr: dst_v6,
                next_header: IpProtocol::Icmpv6,
                payload_len: icmp_repr.buffer_len(),
                hop_limit: 64,
            };
            let mut buf = vec![0u8; ip_repr.buffer_len() + icmp_repr.buffer_len()];
            let mut ip_pkt = Ipv6Packet::new_unchecked(&mut buf);
            ip_repr.emit(&mut ip_pkt);
            let mut icmp_pkt = Icmpv6Packet::new_unchecked(&mut buf[ip_repr.buffer_len()..]);
            icmp_repr.emit(
                &ip_repr.src_addr,
                &ip_repr.dst_addr,
                &mut icmp_pkt,
                &checksum,
            );
            Some(buf)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipv6_udp_and_icmp_unreachable_roundtrip() {
        let src = SocketAddr::new(IpAddr::V6("fd7a:115c:a1e0::2".parse().unwrap()), 52000);
        let dst = SocketAddr::new(IpAddr::V6("fd7a:115c:a1e0::1".parse().unwrap()), 443);
        let pkt = build_udp_ip_packet(src, dst, b"quic-v6").unwrap();
        match inspect_ip_packet(&pkt) {
            Some(InboundPacket::Udp { tuple, payload, .. }) => {
                assert_eq!(tuple.src, src);
                assert_eq!(tuple.dst, dst);
                assert_eq!(payload, b"quic-v6");
            }
            other => panic!("expected IPv6 UDP, got {other:?}"),
        }
        let icmp = build_icmp_port_unreachable(dst.ip(), src.ip(), &pkt).unwrap();
        assert_eq!(icmp[0] >> 4, 6);
        assert_eq!(icmp[6], 58); // ICMPv6 next header
    }
}
