# Pulse · 独立开发者发布看板

在 Finder 中双击本目录的 **index.html**。保留旁边的 **pulse.js**。
不需要账号、密钥、数据库或后台服务。看板不随 App 打包，不读取本机用户的 Breather 历史。

1. 打开或点「刷新」：从 GitHub 读取公开安装包下载次数、未关闭的公开问题和最近一次检查。
   可以在底部切换其他公开的 GitHub 仓库，格式是 `账号/仓库`。
2. 新反馈邮件：在[仓库](https://github.com/zly1203/Breather)的 Watch → Custom
   中选 Issues，或者保留现有的全部订阅。在[通知设置](https://github.com/settings/notifications)
   里确认邮件收件方式。Actions 可以单独选只通知失败。看板本身不会发邮件或修改订阅。
3. 用户反馈：请用户在 Help → Feedback 自行查看和复制摘要。公开问题只贴确认可公开的内容。
   安全问题走[私密渠道](https://github.com/zly1203/Breather/security/advisories/new)。
   后台不会自动收到崩溃、项目名、提示词或使用历史。异常退出也可能是强制退出。
4. 正式官网：在 [Cloudflare Web Analytics](https://developers.cloudflare.com/web-analytics/get-started/)
   添加正式域名。使用手动接入，避免同时自动注入。只在官网独立仓库的
   `dist/visits.js` 配置精确主机名与 **公开 beacon token**，不要用账号 API 密钥。
   发布前核查网站告知与适用同意要求，复测预览域名、隐私信号和实际收数，再更新本看板提示。
   访问量在 Cloudflare 查看，不把私有凭据放进本地网页。

## 如何读数

- 同一个人下载两次会增加两次计数。删除文件、改名、重新上传都可能改变累计结果。
  不统计源代码、校验文件、草稿或预发布。另一个项目按常见安装包扩展名筛选，
  如使用 zip 等其他格式，按项目调整 `releases()`。当前只读最近最多 300 条发布
  和 300 条公开问题（含合并请求，显示前会剔除），达到上限时不冒充完整总数。
- 检查结果对应页面写明的远程分支和运行编号，不代表本机改动已通过，也不代表
  App 在用户电脑上运行正常。接口访问受限、网络失败时，使用右侧 GitHub 链接核实。
- [使用 GitHub 查看下载次数](https://docs.github.com/en/rest/releases/assets) ·
  [配置关注范围](https://docs.github.com/en/subscriptions-and-notifications/get-started/configuring-notifications) ·
  [自动检查邮件](https://docs.github.com/en/subscriptions-and-notifications/how-tos/managing-github-actions-notifications)。
  发布与撤回见[发布清单](../../RELEASE.md)。
