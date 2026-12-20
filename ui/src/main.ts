import { createApp } from 'vue';
import App from './App.vue';
import { activeLocale, ensureLocaleLoaded, resolveLocale } from './i18n';
import './styles/workbench.css';

async function bootstrap() {
  try {
    const cachedLocale = localStorage.getItem('cleardiff.locale.v1');
    if (cachedLocale) {
      activeLocale.value = resolveLocale(cachedLocale);
    }
  } catch {
    // ignore storage errors
  }
  await ensureLocaleLoaded(activeLocale.value);
  createApp(App).mount('#app');
}

void bootstrap();
