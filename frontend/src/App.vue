<script setup lang="ts">
import { RouterView } from 'vue-router'
import { VeyGlassProvider } from '@veydeck/vue'
import { glass } from './suite'
</script>

<template>
  <VeyGlassProvider :glass="glass"><RouterView /></VeyGlassProvider>
</template>
