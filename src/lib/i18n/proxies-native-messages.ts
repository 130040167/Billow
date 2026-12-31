export default {
  '300 ms 内 {0} 个': '{0} under 300 ms',
  '300–800 ms {0} 个': '{0} at 300–800 ms',
  '800 ms 以上 {0} 个': '{0} over 800 ms',
  '代理组快速跳转': 'Jump to a proxy group',
  '全部分组': 'All groups',
  '当前已固定为 {0}。': 'Currently pinned to {0}.',
  '当前已开启「隐藏超时」，已隐藏该组全部 {0} 个超时节点。': '“Hide timed-out” is on; all {0} timed-out nodes in this group are hidden.',
  '当前开启了「隐藏超时」，因此隐藏了全部匹配节点。你可以先显示超时节点，或仅重测超时节点。':
    '“Hide timed-out” is on, so every match is hidden. Show timed-out nodes, or retest only those.',
  '完整链路：{0}': 'Full path: {0}',
  '最终节点：{0}': 'Final node: {0}',
  '最近常用：{0}': 'Recently most used: {0}',
  '未连接，切换节点在连接后生效': 'Offline. Changes apply once connected.',
  '未连接，测速和切换在连接后生效': 'Offline. Connect to test and switch.',
  '查看「{0}」的{1}策略与成员': 'View the {1} policies and members of “{0}”',
  '这个组没有可用节点。如果它来自代理集，请到「配置 · 代理集」检查更新状态。':
    'This group has no nodes. If they come from a proxy provider, check its last update in Profiles > Proxy providers.',
} satisfies Record<string, string>
