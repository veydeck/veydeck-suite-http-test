import { effectScope, defineComponent } from 'vue'
import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { useInitialData } from '@/composables/useInitialData'
import { useRunDetails } from '@/composables/useRunDetails'
import { useWorkspaceFeedback } from '@/composables/useWorkspaceFeedback'

vi.mock('@/suite', () => ({ t: (zh: string) => zh }))

afterEach(() => {
  vi.useRealTimers()
  vi.unstubAllGlobals()
})

describe('工作区错误恢复', () => {
  it('仅重试失败的初始化资源，每批只通知一次', async () => {
    const ok = vi.fn<() => Promise<void>>().mockResolvedValue(undefined)
    const retry = vi
      .fn<() => Promise<void>>()
      .mockRejectedValueOnce(Error('config'))
      .mockResolvedValue(undefined)
    const other = vi
      .fn<() => Promise<void>>()
      .mockRejectedValueOnce(Error('requests'))
      .mockResolvedValue(undefined)
    const report = vi.fn<(error: unknown) => void>()
    const wrapper = mount(
      defineComponent({
        setup: () => useInitialData([ok, retry, other], report),
        template: '<div/>',
      }),
    )
    await flushPromises()
    expect(wrapper.vm.failed).toBe(true)
    expect(report).toHaveBeenCalledTimes(1)
    await wrapper.vm.load()
    expect(ok).toHaveBeenCalledTimes(1)
    expect(retry).toHaveBeenCalledTimes(2)
    expect(wrapper.vm.failed).toBe(false)
    wrapper.unmount()
  })

  it('详情首次失败可重试，连续轮询失败保留结果，恢复后再次通知', async () => {
    vi.useFakeTimers()
    const report = vi.fn<(error: unknown) => void>()
    const success = async () => Response.json({ id: 'a', status: 'running' })
    const fetch = vi
      .fn<typeof globalThis.fetch>()
      .mockRejectedValueOnce(Error('offline'))
      .mockImplementationOnce(success)
      .mockRejectedValueOnce(Error('offline'))
      .mockRejectedValueOnce(Error('offline'))
      .mockImplementationOnce(success)
      .mockRejectedValueOnce(Error('offline'))
    vi.stubGlobal('fetch', fetch)
    const scope = effectScope()
    const details = scope.run(() => useRunDetails(vi.fn<() => void>(), report))!
    await details.followRun('a')
    expect(details.failedRunId.value).toBe('a')
    await details.followRun('a')
    expect(details.failedRunId.value).toBe('')
    await vi.advanceTimersByTimeAsync(2000)
    expect(details.currentRun.value?.id).toBe('a')
    expect(report).toHaveBeenCalledTimes(2)
    await vi.advanceTimersByTimeAsync(2000)
    expect(report).toHaveBeenCalledTimes(3)
    scope.stop()
    expect(vi.getTimerCount()).toBe(0)
  })

  it('切换记录后忽略迟到的失败', async () => {
    const pending = Promise.withResolvers<Response>()
    vi.stubGlobal(
      'fetch',
      vi
        .fn<typeof globalThis.fetch>()
        .mockReturnValueOnce(pending.promise)
        .mockResolvedValueOnce(Response.json({ id: 'b', status: 'done' })),
    )
    const report = vi.fn<(error: unknown) => void>()
    const scope = effectScope()
    const details = scope.run(() => useRunDetails(vi.fn<() => void>(), report))!
    const stale = details.followRun('a')
    await details.followRun('b')
    pending.reject(Error('offline'))
    await stale
    expect(details.currentRun.value?.id).toBe('b')
    expect(report).not.toHaveBeenCalled()
    scope.stop()
  })

  it('通知可关闭或自动消失，卸载后不再弹出', () => {
    vi.useFakeTimers()
    const scope = effectScope()
    const feedback = scope.run(() => useWorkspaceFeedback(String))!
    feedback.report('one')
    feedback.report('two')
    feedback.closeToast(feedback.toasts.value[0]!.id)
    expect(feedback.toasts.value).toHaveLength(1)
    vi.advanceTimersByTime(5000)
    expect(feedback.toasts.value).toHaveLength(0)
    scope.stop()
    feedback.report('late')
    expect(feedback.toasts.value).toHaveLength(0)
  })
})
