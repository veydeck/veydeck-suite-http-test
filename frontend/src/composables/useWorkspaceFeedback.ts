import { onScopeDispose, ref } from 'vue'
import type { ToastItem } from '@veydeck/vue'
import { bridge, t } from '@/suite'

/** 优先交给主控统一通知，独立运行时由套件管理提示的生命周期。 */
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
  function report(cause: unknown, action = t('操作失败', 'Operation failed')) {
    if (disposed) return
    const notification = {
      type: 'error' as const,
      title: t('HTTP 测试', 'HTTP Test') + ' · ' + action,
      message: errorText(cause),
      duration: 5000,
    }
    if (bridge.notify(notification)) return
    const id = String(++sequence)
    toasts.value.push({ id, ...notification })
    timers.set(
      id,
      window.setTimeout(() => closeToast(id), notification.duration),
    )
  }

  onScopeDispose(() => {
    disposed = true
    timers.forEach((timer) => window.clearTimeout(timer))
    timers.clear()
  })
  return { toasts, closeToast, report }
}
