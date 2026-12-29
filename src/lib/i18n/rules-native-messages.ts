/**
 * Rules page copy: the Chinese text passed to `tr()` and its English version.
 * Registered by file name in ui-en.ts; entries here win over the older files.
 */
export default {
  '代理集还没有保存，放弃后无法恢复。': 'This proxy set is not saved yet and cannot be recovered.',
  '规则集还没有保存，放弃后无法恢复。': 'This rule set is not saved yet and cannot be recovered.',
  '这条规则还没有保存，放弃后无法恢复。': 'This rule is not saved yet and cannot be recovered.',
  '{0} 条规则的策略已失效': 'Rules with a missing policy: {0}',
  '还没有自定义规则': 'No custom rules yet',
  '策略「{0}」不存在，应用时会跳过': 'Policy “{0}” does not exist, so this rule is skipped',
  '已更新全部规则集': 'All rule sets updated',
  '1 条规则': '1 rule',
  '已用 {0}%': '{0}% used',
  '剩 {0} 天': '{0}d left',
  '1 项更新失败': '1 update failed',
  '{0} 项更新失败': '{0} updates failed',
  '已跳过：{0}': 'Skipped: {0}',
  '连接后可查看和更新规则集。': 'Connect to view and update rule sets.',
  '连接后可查看和更新代理集。': 'Connect to view and update proxy sets.',
  '没有匹配的规则集': 'No matching rule sets',
  '没有匹配的代理集': 'No matching proxy sets',
  '删除规则集「{0}」？': 'Delete rule set “{0}”?',
  '删除代理集「{0}」？': 'Delete proxy set “{0}”?',
  '使用它的分流规则会一起移除。': 'Rules that use it are removed as well.',
  '其中的节点会从代理组中移除。': 'Its nodes are removed from the proxy groups.',
  '生效规则': 'Active rules',
  '规则集条目': 'Rule set entry',
  '域名、IP 或网址': 'Domain, IP or URL',
  '按匹配值自动判断': 'Set from the match value',
} satisfies Record<string, string>
