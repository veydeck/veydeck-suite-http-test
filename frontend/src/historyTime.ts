/** 连续调试时多条记录可能处于同一秒，显示毫秒方便定位单次请求。 */
const time = {
  hour: '2-digit',
  minute: '2-digit',
  second: '2-digit',
  fractionalSecondDigits: 3,
  hourCycle: 'h23',
} as const
const shortTime = new Intl.DateTimeFormat(undefined, { ...time, month: '2-digit', day: '2-digit' })
const fullTime = new Intl.DateTimeFormat(undefined, {
  ...time,
  year: 'numeric',
  month: '2-digit',
  day: '2-digit',
})

/** 侧栏省略年份，详情使用完整本地日期。 */
export function historyTime(timestamp: number, compact = false) {
  return (compact ? shortTime : fullTime).format(timestamp)
}
