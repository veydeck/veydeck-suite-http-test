import { onScopeDispose, ref } from 'vue'
import { api, type Run } from '@/api'

/** 只跟踪当前选中的记录，忽略切换记录或离开页面后返回的旧结果。 */
export function useRunDetails(update: (run: Run) => void, report: (cause: unknown) => void) {
  const currentRun = ref<Run>()
  const failedRunId = ref('')
  let timer: ReturnType<typeof setTimeout> | undefined
  let sequence = 0
  let disposed = false

  /** 取消待执行的刷新，并令在途请求失效。 */
  function stopRunTracking() {
    sequence++
    clearTimeout(timer)
    failedRunId.value = ''
  }

  /** 首次失败允许用户重试，后续失败保留详情并在恢复之前只通知一次。 */
  async function followRun(id: string) {
    if (disposed) return
    stopRunTracking()
    const active = sequence
    if (currentRun.value?.id !== id) currentRun.value = undefined
    let failed = false

    /** 每次读完再安排下一次刷新，防止慢请求重叠。 */
    async function refresh() {
      try {
        const latest = await api<Run>(`runs/${encodeURIComponent(id)}`)
        if (active !== sequence) return
        failed = false
        currentRun.value = latest
        update(latest)
        if (!['running', 'stopping'].includes(latest.status)) return
      } catch (cause) {
        if (active !== sequence) return
        if (!failed) report(cause)
        failed = true
        if (!currentRun.value) {
          failedRunId.value = id
          return
        }
      }
      timer = setTimeout(refresh, 1000)
    }
    await refresh()
  }

  onScopeDispose(() => {
    disposed = true
    stopRunTracking()
  })
  return { currentRun, failedRunId, followRun, stopRunTracking }
}
