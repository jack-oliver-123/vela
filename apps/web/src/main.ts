import { createPinia } from 'pinia';
import { createApp } from 'vue';
import App from './App.vue';
import { bootstrapAuth } from './lib/auth';
import './styles/app.css';

export const WEB_APP_NAME = 'Vela';

void bootstrapAuth()
  .catch((error: unknown) => {
    console.error('[vela] web bootstrap failed', error);
  })
  .finally(() => {
    createApp(App).use(createPinia()).mount('#app');
  });
