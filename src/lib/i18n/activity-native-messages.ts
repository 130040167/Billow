/**
 * Activity page copy: the Chinese text passed to `tr()` and its English version.
 * Registered by file name in ui-en.ts; entries here win over the older files.
 */
export default {
  // Connections: header, filters and columns
  '搜索网站或应用': 'Search sites or apps',
  '搜索网站、应用、规则或节点。-词 表示排除，/正则/ 按正则匹配': 'Search sites, apps, rules or nodes. -word excludes, /regex/ matches a pattern',
  '范围': 'Show',
  '进行中': 'Open',
  '不分组': 'None',
  '网站': 'Site',
  '按网站': 'By site',
  '网站与应用': 'Site and app',
  '当前速度': 'Current speed',

  '本次流量': 'This session',

  // Connection details
  '编辑规则': 'Edit rule',
  '原来的自定义规则已被删除或修改，请新建规则': 'The custom rule was deleted or changed. Create a new one',
  '{0}，已下载 {1}': '{0}, {1} downloaded',
  '谁在访问': 'App',
  '内核没有提供应用信息': 'The kernel did not report an app',
  '从哪里出去': 'Route',
  '查看代理组': 'View group',
  '查找日志': 'Find in logs',
  '规则文本': 'Rule text',
  '写入覆写': 'Add to override',
  '内核没有提供规则信息': 'The kernel did not report a rule',
  '其他规则都没命中，使用兜底规则': 'No other rule matched, so the final rule applies',
  '域名是 {0}': 'Domain is {0}',
  '域名属于 {0}': 'Domain is under {0}',
  '域名包含 {0}': 'Domain contains {0}',
  '域名符合 {0}': 'Domain matches {0}',
  '网站分类 {0}': 'Site category {0}',
  '目标地区 {0}': 'Destination region {0}',
  '目标是局域网地址': 'Destination is a local network address',
  '目标 IP 属于 {0}': 'Destination IP is in {0}',
  '来源 IP 属于 {0}': 'Source IP is in {0}',
  '应用是 {0}': 'App is {0}',
  '目标端口 {0}': 'Destination port {0}',
  '规则集 {0}': 'Rule set {0}',

  // Logs
  '按级别筛选': 'Filter by level',
  '级别': 'Level',
  '{0} 个级别': '{0} levels',
  '只看{0}级别': 'Show {0} only',
  '当前级别不记录连接': 'Connections are not logged at this level',
  '内核输出级别为「{0}」。切换到信息级别后，新的连接会出现在这里。':
    'The kernel output level is “{0}”. Switch to Info and new connections will show up here.',
  '切换为信息级别': 'Switch to Info',
  '只保留最近 1000 条日志，较早的记录可能已被清除。': 'Only the latest 1000 lines are kept, so older ones may be gone.',
} satisfies Record<string, string>
