package com.mirroring.server;

import android.net.LocalServerSocket;
import android.net.LocalSocket;

import java.io.BufferedInputStream;
import java.io.BufferedOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Entry point launched via `app_process` over ADB:
 *   CLASSPATH=/data/local/tmp/mirroring-server.dex app_process / com.mirroring.server.Server [bitrate] [codec] [fps] [audio]
 */
public final class Server {
    private static final String SOCKET_NAME = "mirroring_app";
    private static final int DEFAULT_BITRATE = 16_000_000;

    public static void main(String[] args) {
        int bitrate = args.length > 0 ? Integer.parseInt(args[0]) : DEFAULT_BITRATE;
        int codec = args.length > 1 ? Integer.parseInt(args[1]) : Protocol.CODEC_H264;
        int maxFps = args.length > 2 ? Integer.parseInt(args[2]) : 0;
        boolean enableAudio = args.length <= 3 || Integer.parseInt(args[3]) != 0;

        try {
            DisplayInfo display = DisplayInfo.queryPrimaryDisplay();
            System.out.println(String.format(
                    "Mirroring Server MRV2 started: %dx%d @ %dHz (rotation=%d, codec=%d, audio=%b)",
                    display.width, display.height, display.refreshRate, display.rotation, codec, enableAudio
            ));

            try (LocalServerSocket serverSocket = new LocalServerSocket(SOCKET_NAME)) {
                final LocalSocket streamSocket = serverSocket.accept();
                final LocalSocket controlSocket = serverSocket.accept();

                final ClipboardBridge clipboard = new ClipboardBridge();
                final InputInjector injector = new InputInjector(display, clipboard);
                final ScreenEncoder screenEncoder = new ScreenEncoder(bitrate, codec, maxFps, injector);
                final AudioEncoder audioEncoder = new AudioEncoder();
                final AtomicBoolean alive = new AtomicBoolean(true);

                final DataOutputStream streamOut = new DataOutputStream(
                        new BufferedOutputStream(streamSocket.getOutputStream(), 65536)
                );

                int audioCodec = (enableAudio && AudioEncoder.isSupported())
                        ? Protocol.AUDIO_AAC
                        : Protocol.AUDIO_NONE;

                Thread controlThread = new Thread(new Runnable() {
                    @Override
                    public void run() {
                        try (DataInputStream in = new DataInputStream(
                                new BufferedInputStream(controlSocket.getInputStream()))) {
                            while (alive.get()) {
                                Protocol.ControlMessage msg = Protocol.readControlMessage(in);
                                if (msg.type == Protocol.CTRL_REQUEST_IDR) {
                                    screenEncoder.requestKeyFrame();
                                } else {
                                    injector.handleControl(msg);
                                }
                            }
                        } catch (IOException e) {
                            System.err.println("Control channel closed: " + e.getMessage());
                        } finally {
                            alive.set(false);
                            screenEncoder.stop();
                            audioEncoder.stop();
                        }
                    }
                }, "mirroring-control");
                controlThread.start();

                if (audioCodec != Protocol.AUDIO_NONE) {
                    Thread audioThread = new Thread(new Runnable() {
                        @Override
                        public void run() {
                            audioEncoder.stream(streamOut);
                        }
                    }, "mirroring-audio");
                    audioThread.setDaemon(true);
                    audioThread.start();
                }

                Thread clipboardThread = new Thread(new Runnable() {
                    @Override
                    public void run() {
                        String lastClip = null;
                        while (alive.get()) {
                            try {
                                Thread.sleep(1000);
                                String current = clipboard.getText();
                                if (current != null && !current.isEmpty() && !current.equals(lastClip)) {
                                    lastClip = current;
                                    Protocol.writeClipboard(streamOut, current);
                                }
                            } catch (InterruptedException ie) {
                                break;
                            } catch (Throwable ignored) {
                            }
                        }
                    }
                }, "mirroring-clipboard");
                clipboardThread.setDaemon(true);
                clipboardThread.start();

                try {
                    screenEncoder.stream(streamOut, display, audioCodec);
                } finally {
                    alive.set(false);
                    audioEncoder.stop();
                    // Always restore physical screen power on exit
                    DisplayInfo.setDisplayPowerMode(2);
                    try {
                        streamSocket.close();
                    } catch (IOException ignored) {
                    }
                    try {
                        controlSocket.close();
                    } catch (IOException ignored) {
                    }
                }
            }
        } catch (Throwable t) {
            t.printStackTrace();
            System.exit(1);
        }
    }
}
