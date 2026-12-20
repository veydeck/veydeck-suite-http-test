<script setup lang="ts">
import { computed } from 'vue'
import { VeyTable, VeyTooltip } from '@veydeck/vue'
import type { Run } from '../api'
import { t } from '../suite'

const props = defineProps<{ run: Run; errorText: (code: string) => string }>()
const metrics = computed(() => props.run.metrics)
const format = (value: number) => value.toLocaleString(undefined, { maximumFractionDigits: 2 })
const percent = (value: number) => format(value * 100) + '%'
const duration = (value: number) => format(value) + ' ms'
const stepColumns = computed(() => [
  { prop: 'step', align: 'left' as const, label: t('步骤', 'Step') },
  { prop: 'requests', align: 'right' as const, label: t('次数', 'Count') },
  { prop: 'success', align: 'right' as const, label: t('成功率', 'Success') },
  { prop: 'errors', align: 'right' as const, label: t('错误', 'Errors') },
  { prop: 'duration', align: 'right' as const, label: t('平均耗时', 'Mean') },
  { prop: 'p95', align: 'right' as const, label: 'P95' },
])
const stepRows = computed(() =>
  (metrics.value?.steps ?? []).map((step, index) => ({
    order: index + 1,
    step: index + 1 + '. ' + step.name,
    requests: step.requests,
    errors: step.errors,
    success: step.requests ? percent(1 - step.errors / step.requests) : '—',
    duration: step.requests ? duration(step.averageMs) : '—',
    p95: step.requests && metrics.value?.options ? duration(step.p95Ms) : '—',
  })),
)

/** 早期记录没有并发快照，仅展示已采集的指标。 */
const iterationStats = computed(() => {
  const m = metrics.value
  if (!m) return []
  return [
    ...(m.options
      ? [
          [
            t('执行中迭代', 'Active iterations'),
            m.activeUsers,
            t(
              '已发出首个请求且尚未结束的迭代，包含步骤间的限速等待。',
              'Started iterations, including waits between steps.',
            ),
          ],
          [
            t('峰值并发迭代', 'Peak iterations'),
            m.peakUsers,
            t(
              '同时执行的迭代数峰值，首次发出请求前的等待不计入。',
              'Peak overlapping iterations, excluding waits before first dispatch.',
            ),
          ],
          [
            t('峰值并发请求', 'Peak requests'),
            m.peakRequests,
            t(
              '同时在途的请求数峰值。全局限速或响应快时可能低于配置并发。',
              'Peak in-flight requests. Rate limits or fast responses can reduce overlap.',
            ),
          ],
        ]
      : []),
    [t('迭代/秒', 'Iterations/s'), format(m.iterations / Math.max(m.elapsedSecs, 0.001))],
    [t('成功迭代', 'Passed'), m.successfulIterations],
    [t('失败迭代', 'Failed'), m.iterations - m.successfulIterations],
    ...(m.options ? [[t('中断迭代', 'Interrupted'), m.interruptedIterations]] : []),
  ]
})
</script>

<template>
  <section v-if="metrics" class="run-metrics" data-ui="run-metrics">
    <div class="summary" data-ui="run-options">
      <template v-if="metrics.options">
        <span>{{
          metrics.scenario ? t('场景压测', 'Scenario') : t('单请求压测', 'Single request')
        }}</span>
        <VeyTooltip
          :text="
            t(
              '独立执行的用户数上限。所有用户共享全局 RPS 限制。',
              'Maximum users sharing the global RPS limit.',
            )
          "
          ><span class="metric-help"
            >{{ t('配置并发用户', 'Configured users') }} {{ metrics.options.concurrency }}</span
          ></VeyTooltip
        >
        <span>{{ t('全局上限', 'Limit') }} {{ metrics.options.rpsLimit }} RPS</span>
      </template>
      <span
        >{{ t('已运行', 'Elapsed') }} {{ format(metrics.elapsedSecs)
        }}{{ metrics.options ? ' / ' + metrics.options.durationSecs : '' }} s</span
      >
    </div>
    <dl class="stats">
      <div>
        <dt>
          <VeyTooltip
            :text="
              t(
                '从启动到当前累计发出的请求数 ÷ 已运行秒数，包含在途请求。',
                'Total dispatches divided by elapsed seconds, including in-flight requests.',
              )
            "
            ><span class="metric-help">RPS</span></VeyTooltip
          >
        </dt>
        <dd>{{ format(metrics.rps) }}</dd>
      </div>
      <div>
        <dt>{{ t('请求数', 'Requests') }}</dt>
        <dd>{{ metrics.requests }}</dd>
      </div>
      <div>
        <dt>{{ t('错误率', 'Error rate') }}</dt>
        <dd>{{ metrics.requests ? percent(metrics.errorRate) : '—' }}</dd>
      </div>
      <div>
        <dt>{{ t('平均耗时', 'Mean') }}</dt>
        <dd>{{ metrics.requests && metrics.options ? duration(metrics.averageMs) : '—' }}</dd>
      </div>
      <div>
        <dt>
          <VeyTooltip
            :text="
              t(
                '成功迭代 ÷（成功迭代 + 失败迭代），不计执行中和中断的迭代。',
                'Passed divided by passed plus failed. Excludes active and interrupted iterations.',
              )
            "
            ><span class="metric-help">{{ t('迭代成功率', 'Iteration success') }}</span></VeyTooltip
          >
        </dt>
        <dd>{{ metrics.iterations ? percent(metrics.iterationSuccessRate) : '—' }}</dd>
      </div>
    </dl>
    <dl class="iterations" data-ui="iteration-stats">
      <div v-for="[label, value, hint] in iterationStats" :key="label">
        <dt>
          <VeyTooltip v-if="hint" :text="String(hint)"
            ><span class="metric-help">{{ label }}</span></VeyTooltip
          ><template v-else>{{ label }}</template>
        </dt>
        <dd>{{ value }}</dd>
      </div>
    </dl>
    <h3>{{ t('步骤表现', 'Step results') }}</h3>
    <VeyTable :data="stepRows" :columns="stepColumns" row-key="order" data-ui="run-steps" />
    <div class="breakdown">
      <section>
        <h3>
          <VeyTooltip
            :text="
              t(
                'P50、P95、P99 分别为第 50、95、99 百分位，取最近最多 8192 条样本。步骤 P95 按步骤单独采样。',
                'Percentiles use up to 8192 recent samples, separately per step.',
              )
            "
            ><span class="metric-help">{{ t('响应时间', 'Response time') }}</span></VeyTooltip
          >
        </h3>
        <dl>
          <template
            v-for="(value, key) in { P50: metrics.p50Ms, P95: metrics.p95Ms, P99: metrics.p99Ms }"
            :key="key"
            ><dt>{{ key }}</dt>
            <dd>{{ metrics.requests ? duration(value) : '—' }}</dd></template
          >
        </dl>
      </section>
      <section v-if="Object.keys(metrics.statuses).length">
        <h3>{{ t('HTTP 状态码', 'HTTP status codes') }}</h3>
        <dl>
          <template v-for="(value, key) in metrics.statuses" :key="key"
            ><dt>{{ key }}</dt>
            <dd>{{ value }}</dd></template
          >
        </dl>
      </section>
      <section v-if="Object.keys(metrics.errorKinds).length">
        <h3>{{ t('失败分类', 'Errors') }}</h3>
        <dl>
          <template v-for="(value, key) in metrics.errorKinds" :key="key"
            ><dt>{{ errorText(key) }}</dt>
            <dd>{{ value }}</dd></template
          >
        </dl>
      </section>
    </div>
  </section>
</template>
<style scoped>
.metric-help {
  cursor: help;
  text-decoration: underline dotted var(--vdl-border-default);
  text-underline-offset: 4px;
}
.run-metrics [data-ui='run-steps'] {
  height: auto;
}
.run-metrics {
  overflow: auto;
  min-height: 0;
  font-variant-numeric: tabular-nums;
}
.summary,
.stats,
.iterations,
.breakdown {
  display: grid;
  grid-auto-flow: column;
  grid-auto-columns: minmax(0, 1fr);
  gap: var(--vdl-space-3);
  padding-block: var(--vdl-space-3);
}
.summary {
  display: flex;
  gap: var(--vdl-space-5);
  color: var(--vdl-text-secondary);
}
.summary span:last-child {
  margin-inline-start: auto;
}
.stats {
  background: var(--vdl-bg-muted);
  border-radius: var(--vdl-radius-md);
  padding-inline: var(--vdl-space-3);
}
dt {
  color: var(--vdl-text-secondary);
}
dd {
  margin: 0;
  font-weight: 600;
}
.stats dd {
  font: 650 20px/1.6 var(--vdl-font-mono, monospace);
}
.iterations {
  padding-inline: var(--vdl-space-3);
  border-bottom: 1px solid var(--vdl-border-subtle);
}
.iterations dd {
  margin-top: var(--vdl-space-1);
  font-size: 16px;
}
h3 {
  margin: var(--vdl-space-3) 0 var(--vdl-space-2);
}
.breakdown {
  gap: var(--vdl-space-5);
  padding-top: 0;
}
.breakdown dl {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  row-gap: var(--vdl-space-2);
  overflow-wrap: anywhere;
}
.breakdown dd {
  text-align: end;
}
</style>
