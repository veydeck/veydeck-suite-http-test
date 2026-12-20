import { createApp } from 'vue'
import App from './App.vue'
import router from './router'
import { bridge } from './suite'
import '@veydeck/vue/style.css'
import './style.css'

const app = createApp(App)
app.use(router)
app.mount('#app')
bridge.ready()
