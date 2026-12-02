# stoat-pcap

Offline packet-capture inspection for StoatOS. It reads classic pcap files and
prints the link frame, IPv4/TCP/UDP/ICMP flow, HTTP request, DNS question and
TLS ClientHello SNI a packet carries. It never opens a network device, so it
needs no capture privilege: give it a file another tool produced.

This is an independent implementation for StoatOS, MIT licensed. The pcap file
format and the protocol layouts come from their public specifications; the
command's design follows the practice established by tcpdump/libpcap and
Wireshark, which are credited as inspiration and are not copied here.

Exit status is 0 for a clean capture, 1 for an unreadable or unsupported file,
and 2 when a packet is malformed, truncated or carries a bad IPv4 checksum.
The last case is deliberate: an analyst must not mistake a damaged capture for
a clean one.

Limits: classic pcap only (not pcapng), Ethernet and raw-IPv4 link types, no
TCP reassembly, no compressed DNS names, and no IPv6 transport parsing. TLS
inspection reads the cleartext ClientHello only; it does not decrypt traffic.
