import { bootstrapApplication } from '@angular/platform-browser';
import { appConfig } from './app/app.config';
import { App } from './app/app';
import { initTheme } from './app/core/theme';

// Set the light or dark theme before the first paint.
initTheme();

bootstrapApplication(App, appConfig)
  .catch((err) => console.error(err));
