package com.mirroring.server;

import android.net.LocalServerSocket;
import android.net.LocalSocket;

import java.io.BufferedInputStream;
import java.io.BufferedOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;

/**
 * Entry point launched via `app_process` over ADB:
 *   CLASSPATH=/data/local/tmp/mirroring-server.dex app_process / com.mirroring.server.Server [bitrate] [codec] [fps]
 */
public final class Server {
    private static final String SOCKET_NAME = "mirroring_app";
    private static final int DEFAULT_BITRATE = 16_000_000; // 16 Mbps for native res @ 60-120fps

    public static void main(String[] args) {
        int bitrate = args.length > 0 ? Integer.parseInt(args[0]) : DEFAULT_BITRATE;
        int codec = args.length > 1 ? Integer.parseInt(args[1]) : Protocol.CODEC_H264;
        int maxFps = args.length > 2 ? Integer.parseInt(args[2]) : 0; // 0 = native refresh rate

        try {
            DisplayInfo display = DisplayInfo.queryPrimaryDisplay();
            System.out.println(String.format(
                    "Mirroring Server started: %dx%d @ %dHz (rotation=%d)",
                    display.width, display.height, display.refreshRate, display.rotation
            ));

            try (LocalServerSocket serverSocket = new LocalServerSocket(SOCKET_NAME)) {
                // Connection 1: Video stream
                LocalSocket videoSocket = serverSocket.accept();
                // Connection 2: Control channel
                LocalSocket controlSocket = serverSocket.accept();

                ScreenEncoder encoder = new ScreenEncoder(bitrate, codec, maxFps);
                InputInjector injector = new InputInjector(display);

                Thread controlThread = new Thread(new Runnable() {
                    @Override
                    public void run() {
                        try (DataInputStream in = new DataInputStream(
                                new BufferedInputStream(controlSocket.getInputStream()))) {
                            while (true) {
                                Protocol.ControlMessage msg = Protocol.readControlMessage(in);
                                if (msg.type == Protocol.CTRL_REQUEST_IDR) {
                                    encoder.requestKeyFrame();
                                } else {
                                    injector.handleControl(msg);
                                }
                            }
                        } catch (IOException e) {
                            System.err.println("Control channel closed: " + e.getMessage());
                            encoder.stop();
                        }
                    }
                }, "mirroring-control");
                controlThread.start();

                try (DataOutputStream out = new DataOutputStream(
                        new BufferedOutputStream(videoSocket.getOutputStream(), 65536))) {
                    encoder.stream(out, display);
                }

                videoSocket.close();
                controlSocket.close();
            }
        } catch (Throwable t) {
            t.printStackTrace();
            System.exit(1);
        }
    }
}
