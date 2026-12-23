# focus-clock-tracking

[English](README.md)

我用 Rust 写了这个 Windows 小工具，给自己做专注计时，也方便回顾一天的时间都花在了哪里。它在本地运行，不需要注册账号，也不依赖云服务。

| 专注 | 回顾 | 应用使用 |
| --- | --- | --- |
| ![25 分钟倒计时，可选填专注主题](assets/screenshots/focus.png) | ![四次专注的主题、起止时间和时长](assets/screenshots/retrospective.png) | ![当天的时间线和各应用的使用时长](assets/screenshots/app-usage.png) |

1. **专注**：选择 10、15、20 或 25 分钟，按需填写主题，点击**开始专注**。
2. **回顾**：查看已完成的专注记录，点击**使用详情**，了解这段时间切换过哪些应用。
3. **应用使用**：点击**开启记录**，查看全天的应用使用情况。在周报或月报的图表中选择一天，点击**时间线**，查看每次使用的起始时间和时长。

要在关闭窗口后继续计时，选择**应用 → 后台运行**。要完全退出，右键单击系统托盘图标，选择**退出**。

## 在 Windows 上运行

安装 [rustup](https://rustup.rs/) 后，在项目根目录打开 PowerShell，运行：

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu --profile minimal
.\build.ps1
.\target\release\focus-clock-tracking.exe
```

**隐私**：全天记录默认关闭。专注期间的应用记录可在**应用**菜单中单独设置。应用日志只记录前台应用名称和使用时段，不记录窗口标题、网址或按键内容。数据保存在本机的 `%LOCALAPPDATA%\FocusClock`。全天日志上限为 16 MB，时间线最多保留 90 天，汇总数据最多保留 12 个月。
