// Optional loopback client. Run from a Mihomo Alpha checkout so all protocol
// and transport code comes from the same upstream Go module as its CLI.
package main

import (
	"bytes"
	"context"
	"io"
	"net"
	"os"
	"time"

	webrtc "github.com/metacubex/mihomo/transport/webrtc-obfs"
	"github.com/metacubex/quic-go"
	qtls "github.com/metacubex/sing-quic"
	"github.com/metacubex/sing-quic/hysteria2"
	M "github.com/metacubex/sing/common/metadata"
	"github.com/metacubex/tls"
)

func check(err error) {
	if err != nil {
		panic(err)
	}
}

func loopback(port string) *net.UDPAddr {
	addr, err := net.ResolveUDPAddr("udp4", net.JoinHostPort("127.0.0.1", port))
	check(err)
	return addr
}

func main() {
	server, sink, echo := loopback(os.Args[1]), loopback(os.Args[2]), loopback(os.Args[3])
	ctx, cancel := context.WithTimeout(context.Background(), 12*time.Second)
	defer cancel()
	client, err := hysteria2.NewClient(hysteria2.ClientOptions{
		Context: ctx, UdpMTU: 1197, Password: "hysteria2-listener-secret", ServerAddress: M.SocksaddrFromNet(server),
		TLSConfig: &tls.Config{InsecureSkipVerify: true, ServerName: "localhost"},
		QuicDialer: qtls.QuicDialerFunc(func(ctx context.Context, _ string, _ qtls.PacketDialer, tc *tls.Config, cfg *quic.Config, _ bool) (net.PacketConn, *quic.Conn, error) {
			socket, err := net.ListenPacket("udp4", "127.0.0.1:0")
			check(err)
			pc := webrtc.WrapClientPacketConnWithConfig(socket, webrtc.ClientConfig{STUNSecret: webrtc.DeriveSTUNSecret("test-obfs")})
			// Alpha 4629332 reads the binding and DTLS responses directly on
			// first WriteTo. Send its regular idle frame before starting QUIC,
			// so no other reader can consume those handshake packets.
			_, err = pc.WriteTo(nil, server)
			check(err)
			conn, err := quic.Dial(ctx, pc, server, tc, cfg)
			return pc, conn, err
		}),
	})
	check(err)
	defer client.CloseWithError(nil)
	stream, err := client.DialConn(ctx, M.SocksaddrFromNet(sink))
	check(err)
	defer stream.Close()
	deadline, _ := ctx.Deadline()
	check(stream.SetDeadline(deadline))
	_, err = stream.Write([]byte("go-webrtc-tcp\r\n\r\n"))
	check(err)
	ack := []byte("HTTP/1.1 200 Connection Established\r\n\r\nsink-ack")
	reply := make([]byte, len(ack))
	_, err = io.ReadFull(stream, reply)
	check(err)
	if !bytes.Equal(ack, reply) {
		panic("TCP reply mismatch")
	}

	udp, err := client.ListenPacket(ctx)
	check(err)
	defer udp.Close()
	check(udp.SetReadDeadline(deadline))
	data := make([]byte, 3000)
	for i := range data {
		data[i] = byte(i % 251)
	}
	_, err = udp.WriteTo(data, echo)
	check(err)
	buffer := make([]byte, 4096)
	n, from, err := udp.ReadFrom(buffer)
	check(err)
	if from.String() != echo.String() || !bytes.Equal(buffer[:n], data) {
		panic("UDP reply mismatch")
	}
}
