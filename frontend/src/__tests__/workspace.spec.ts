import { effectScope, defineComponent } from 'vue'
import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import App from '@/App.vue'
import router from '@/router'
import { useInitialData } from '@/composables/useInitialData'
import { useRunDetails } from '@/composables/useRunDetails'
import { useWorkspaceFeedback } from '@/composables/useWorkspaceFeedback'

const notify = vi.hoisted(() => vi.fn<() => boolean>())
vi.mock('@/suite', () => ({ bridge: { notify }, english: { value: false }, t: (zh: string) => zh }))

afterEach(() => {
  notify.mockReset()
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

  it('主控接收通知后不重复展示本地 Toast', () => {
    notify.mockReturnValue(true)
    const scope = effectScope()
    const feedback = scope.run(() => useWorkspaceFeedback(String))!
    feedback.report('请检查证书', '请求失败')
    expect(notify).toHaveBeenCalledExactlyOnceWith({
      type: 'error',
      title: 'HTTP 测试 · 请求失败',
      message: '请检查证书',
      duration: 5000,
    })
    expect(feedback.toasts.value).toHaveLength(0)
    scope.stop()
    feedback.report('late')
    expect(notify).toHaveBeenCalledTimes(1)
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

describe('单次请求执行结果', () => {
  /** 通过实际的请求表单和路由检查发送后的页面状态。 */
  async function mountRequests(send: () => Response) {
    vi.stubGlobal('fetch', async (url: URL) => {
      if (url.pathname.endsWith('/send')) return send()
      if (url.pathname.endsWith('/config'))
        return Response.json({ limits: { concurrency: 4, durationSecs: 30, rpsLimit: 20 } })
      return Response.json([])
    })
    await router.push('/requests')
    const wrapper = mount(App, { global: { plugins: [router] } })
    await flushPromises()
    return wrapper
  }

  it('缺少变量时只通知一次，保留字段标记并允许原地修改', async () => {
    notify.mockReturnValue(true)
    const wrapper = await mountRequests(() =>
      Response.json(
        { error: 'missingVariable', missingVariable: { field: 'host', name: 'host' } },
        { status: 400 },
      ),
    )
    try {
      const host = wrapper.get('input[aria-label="Host"]')
      await host.setValue('{{host}}')
      await wrapper.get('[data-ui="request-bar"]').trigger('submit')
      await flushPromises()
      expect(notify).toHaveBeenCalledExactlyOnceWith(
        expect.objectContaining({
          message: expect.stringContaining('缺少 Host 使用的变量「host」'),
        }),
      )
      expect(wrapper.find('[data-ui="request-editor"]').exists()).toBe(true)
      expect(host.attributes('aria-invalid')).toBe('true')
      await host.setValue('example.test')
      expect(host.attributes('aria-invalid')).toBeUndefined()
    } finally {
      wrapper.unmount()
    }
  })

  it('证书失败只通知一次并停留在编辑器，真实的 502 正常预览，重试超时清空旧响应', async () => {
    notify.mockReturnValue(true)
    const send = vi
      .fn<() => Response>()
      .mockReturnValueOnce(Response.json({ kind: 'failure', error: 'tlsCertificateError' }))
      .mockReturnValueOnce(
        Response.json({
          kind: 'response',
          status: 502,
          elapsedMs: 10,
          headers: [],
          body: 'gateway',
          bodyBytes: 7,
          truncated: false,
        }),
      )
      .mockReturnValueOnce(Response.json({ kind: 'failure', error: 'timeout' }))
    const wrapper = await mountRequests(send)
    try {
      await wrapper.get('input[aria-label="Host"]').setValue('example.test')
      await wrapper.get('[data-ui="request-bar"]').trigger('submit')
      await flushPromises()
      expect(notify).toHaveBeenCalledExactlyOnceWith(
        expect.objectContaining({
          title: 'HTTP 测试 · 请求失败',
          message: expect.stringMatching(/信任链.*配置 → 请求.*跳过 TLS 证书校验/),
        }),
      )
      expect(wrapper.find('[data-ui="request-editor"]').exists()).toBe(true)
      expect(wrapper.text()).not.toContain('证书校验失败')
      await wrapper.get('[data-ui="request-bar"]').trigger('submit')
      await flushPromises()
      expect(wrapper.get('[data-ui="response"]').text()).toContain('502')
      expect(wrapper.get('[data-ui="body-preview"]').text()).toBe('gateway')
      expect(notify).toHaveBeenCalledTimes(1)

      await wrapper.get('[data-ui="request-bar"]').trigger('submit')
      await flushPromises()
      expect(notify).toHaveBeenCalledTimes(2)
      expect(notify).toHaveBeenLastCalledWith(expect.objectContaining({ message: '请求超时。' }))
      const panel = wrapper.get('[data-ui="response"]')
      expect(panel.text()).toBe('发送后在这里查看响应')
    } finally {
      wrapper.unmount()
    }
  })
})
