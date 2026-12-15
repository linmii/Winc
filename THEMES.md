# 原生主题包

OneDark Pro（深色）、Catppuccin Latte 和 Atom One Light（浅色）已改为 [Winc-plugin](https://github.com/linmii/Winc-plugin) 的原生主题包。原版及自定义版 Winc 0.3.601 起均可安装，无需 Rhai。

1. 在“设置 → 插件 → 添加插件”中选择 `themes-1.0.0.zip` 或插件仓库的 `plugins/themes` 目录，安装并启用。
2. 在主题设置里重新选择浅色、深色主题。插件使用新的 ID，不会接管原先的内置主题设置。

| 原内置主题 ID | 原生插件主题 ID | 自定义副本的 `base` |
| --- | --- | --- |
| `one-dark-pro-italic-vivid` | `plugin:linmii.themes/one-dark-pro.json` | `winc-night` |
| `catppuccin-latte` | `plugin:linmii.themes/catppuccin-latte.json` | `winc-day` |
| `atom-one-light` | `plugin:linmii.themes/atom-one-light.json` | `winc-day` |

若旧的自定义主题以这三个内置主题为基础，请按表替换 JSON 的 `base`。该字段只接受内置主题 ID。

每份配置包含 43 个原生颜色值，包括半透明选区、语法色和终端 ANSI 色。侧栏、光标、搜索高亮等由 Winc 推算，部分语法类别共用颜色。原生主题不指定斜体。

本自定义版的“关键字斜体”开关独立于主题，对应 `editor.keywordItalic`，默认关闭。注释由“注释斜体”单独控制。
