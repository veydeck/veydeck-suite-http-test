import { onScopeDispose, ref } from 'vue'
import type { ToastItem } from '@veydeck/vue'
import { t } from '@/suite'

/** 在工作区外展示操作错误，离开套件时清理计时器和迟到的通知。 */
export function useWorkspaceFeedback(errorText: (cause: unknown) => string) {
  const toasts = ref<ToastItem[]>([])
  const timers = new Map<string, number>()
  let sequence = 0
  let disposed = false

  /** 手动关闭和自动消失共用同一条清理路径。 */
  function closeToast(id: string) {
    window.clearTimeout(timers.get(id))
    timers.delete(id)
    toasts.value = toasts.value.filter((item) => item.id !== id)
  }

  /** 手动操作每次失败都反馈，轮询由对应任务控制故障周期。 */
  function report(cause: unknown) {
    if (disposed) return
    const id = String(++sequence)
    toasts.value.push({
      id,
      type: 'error',
      title: t('操作失败', 'Operation failed'),
      message: errorText(cause),
    })
    timers.set(
      id,
      window.setTimeout(() => closeToast(id), 5000),
    )
  }

  onScopeDispose(() => {
    disposed = true
    timers.forEach((timer) => window.clearTimeout(timer))
    timers.clear()
  })
  return { toasts, closeToast, report }
}
