import { onMounted, onScopeDispose, ref } from 'vue'

/** 分别提交已成功的资源，重试时只读取上次失败的部分。 */
export function useInitialData(tasks: (() => Promise<void>)[], report: (cause: unknown) => void) {
  const pending = new Set(tasks)
  const loading = ref(false)
  const failed = ref(false)
  let disposed = false

  /** 合并同批初始化错误，避免服务离线时同时弹出多条通知。 */
  async function load() {
    if (loading.value || disposed) return
    loading.value = true
    const results = await Promise.allSettled(
      [...pending].map(async (task) => {
        await task()
        pending.delete(task)
      }),
    )
    if (disposed) return
    const failure = results.find((result) => result.status === 'rejected')
    failed.value = !!failure
    loading.value = false
    if (failure) report(failure.reason)
  }

  onMounted(load)
  onScopeDispose(() => {
    disposed = true
  })
  return { loading, failed, load }
}
