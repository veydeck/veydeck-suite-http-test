import { createRouter, createWebHashHistory } from 'vue-router'
import Workspace from '../HttpTestWorkspace.vue'

/** 用 hash 路由保持套件代理前缀和浏览器导航稳定。 */
export default createRouter({
  history: createWebHashHistory(),
  routes: [
    { path: '/', redirect: '/requests' },
    { path: '/requests', name: 'requests', component: Workspace },
    { path: '/requests/response', name: 'response', component: Workspace },
    { path: '/scenarios', name: 'scenarios', component: Workspace },
    { path: '/load-test', name: 'loadTest', component: Workspace },
    { path: '/runs', name: 'runs', component: Workspace },
    { path: '/variables', name: 'variables', component: Workspace },
    { path: '/settings', name: 'settings', component: Workspace },
  ],
})
