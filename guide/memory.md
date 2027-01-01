# Memory

[Back to the README](../README.md)

| Windows 11, the same real account signed in to both, idle | Processes | Private memory | Committed memory | CPU (one core) |
|---|---:|---:|---:|---:|
| Walrust, a test build of 0.6 | 1 | 38.0 MB | 41.5 MB | 0.0% |
| WhatsApp Desktop 2.2649.103.0 | 9 | 500.5 MB | 1,255.9 MB | 0.3% |

Median of 6 readings on one PC (Ryzen 7 170, 24 GB RAM) on 27 December 2026, counting every child process. The account has about 100,000 messages, and Walrust had been opened 11 minutes before, used, and then left alone for a few minutes. Your numbers will differ.

With the sample chats of `--demo`, on the same PC on 30 December 2026:

| | 0.8.0 | 0.8.1 | 0.9.0 |
|---|---:|---:|---:|
| Window there after | 0.47 s | 0.43 s | 0.51 s |
| At rest, private memory | 12.2 MB | 12.3 MB | 12.3 MB |
| At rest, CPU | 0% | 0% | 0% |
| At most while in use, committed | 70 MB | 72 MB | 73 MB |
| Everything closed again, committed | 21.3 MB | 21.6 MB | 22.5 MB |

The first three are the median of 3 starts, taking turns: `bench\start.ps1`. 0.9.0 had a round of its own next to 0.8.1, whose window took 0.56 s that time. So had 0.9.1 next to 0.9.0, on 1 January 2027: both windows took 0.51 s, with 12.2 MB at rest against 12.4 MB. 0.9.2 next to 0.9.1, on the same day, with 7 starts each: 0.47 s against 0.50 s, and 12.2 MB at rest for both. The others are from the test below.

**It does not keep growing.** The same things were done 17 times over: open eight chats, scroll back, look at photos and stickers, search, open the settings, start a call, and since 0.9.2 also read a PDF, watch a video, hear a voice message, look at status updates, choose a file to send and take it back, peek at a chat and open its info page. After each round, with everything closed, Walrust had as much memory as after the first ones, and no more threads or handles. Left alone for nine minutes, 0.9.1 went from 13.5 down to 12.7 MB (committed). Measure it with `bench\laps.ps1`.

**In a group video call** only the people you see are drawn. With 31 people sending and nine of them on the page, Walrust 0.8.1 and 0.9.0 both took about 60 MB and 6 to 7% of the processor (the same PC, `--demo`, made-up pictures of 640 × 480, 15 a second). A few seconds after hanging up it was back at 17 MB. Measure it with `cargo run --release --example crowd -- 9 20 window`.

**In use it takes more:** 108 to 138 MB (committed) with the same account while chats, photos and stickers were being opened. Pictures are kept for a while so that scrolling stays smooth. One minute after you leave the window most of that goes back to Windows: in this test it fell from 122 to 39 MB.

Measure them with both apps open:

```powershell
powershell -ExecutionPolicy Bypass -File bench\compare.ps1
```

## Compared with ZapFast

[ZapFast](https://github.com/crmne/zapfast) is also written in Rust and uses the same WhatsApp library. It is more mature and runs on more systems. Choose it if you need several numbers at once. Walrust aims to be as light as possible on Windows, with the layout of WhatsApp.

| | Walrust | ZapFast 0.22.2 |
|---|---|---|
| Idle RAM | 38.0 MB on Windows 11 (private memory) | about 200 MB on Linux (PSS) |
| Runs on | Windows, Linux (new) | Windows, macOS, Linux |
| Windows download (zip) | 23.1 MB | 34.8 MB |
| Graphics card | not needed | OpenGL 2.1 |
| Post status, create communities | yes, communities are experimental | not yet |
| Voice and video calls | yes, experimental | yes, groups are experimental |
| Answer messages with buttons from businesses | not yet | yes |
| Chat database | encrypted, key kept by Windows | encrypted, key kept by the system |
| Several numbers at once | one at a time | yes |
| Interface languages | 5, two of them machine-translated | 18 |
| Licence | GPL-3.0 | MIT |

The two RAM figures come from different PCs, systems and ways of counting, so they are not a direct contest. What is said about ZapFast comes from its own [measurements](https://zapfast.rocks/benchmarks/) and [documentation](https://zapfast.rocks/what-is-zapfast/), read on 27 December 2026.
