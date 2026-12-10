import { createPinia } from 'pinia';
import { createApp } from 'vue';
import App from './App.vue';
import './styles/app.css';

export const WEB_APP_NAME = 'Vela';

createApp(App).use(createPinia()).mount('#app');
