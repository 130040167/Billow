/**
 * Proxies page copy: the Chinese text passed to `tr()` and its English version.
 * Registered by file name in ui-en.ts; entries here win over the older files.
 */
export default {
  '搜索节点': 'Search nodes',
  '切换代理组': 'Switch group',
  '没有匹配的代理组': 'No matching groups',
  '显示 {0} 个自动组': 'Show {0} automatic groups',
  '打开代理组「{0}」': 'Open group “{0}”',
  '打开这个代理组': 'Open this group',
  '当前线路': 'Current route',
  '{0} / {1} 个节点': '{0} of {1} nodes',
  '快': 'Fast',
  '中等': 'Fair',
  '慢': 'Slow',
  '这个组没有可用节点。如果它来自代理集，请到「配置 · 代理集」检查更新状态。':
    'This group has no nodes. If they come from a proxy provider, check its last update in Profiles > Proxy providers.',
  '「隐藏超时」已开启。可以显示这些节点，或重新测速。': 'Hide timeouts is on. Show these nodes, or test them again.',
  '这个组没有符合筛选条件的节点': 'No nodes in this group match the filters',
  '当前筛选：{0}': 'Filters: {0}',
  '自动隐藏连续超时的节点': 'Nodes that keep timing out are hidden',
  '选搜索结果': 'Select results',
  '选中正在显示的 {0} 个节点': 'Select the {0} nodes shown',
  '点选节点加入批量带宽测速队列 · 已选 {0} 个，其中 {1} 个不在当前列表':
    'Click nodes to queue for batch speed test · {0} selected, {1} not in this list',
  '搜索结果中没有可测速的节点': 'No nodes to test in the search results',
  '当前筛选下没有可测速的节点': 'No nodes to test match the filters',
  '这个组没有可测速的节点': 'This group has no nodes to test',
  '没有显示的节点': 'No nodes shown',
} satisfies Record<string, string>
