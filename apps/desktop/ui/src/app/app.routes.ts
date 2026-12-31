import { Routes } from '@angular/router';

export const routes: Routes = [
  { path: 'settings', title: 'LocalMinutes settings', loadComponent: () => import('./settings/settings-page').then((m) => m.SettingsPage) },
  { path: 'consent', title: 'LocalMinutes: record this meeting?', loadComponent: () => import('./consent/consent-page').then((m) => m.ConsentPage) },
  {
    path: '',
    loadComponent: () => import('./review/review-shell').then((m) => m.ReviewShell),
    children: [
      { path: '', pathMatch: 'full', redirectTo: 'meetings' },
      { path: 'meetings', title: 'LocalMinutes', loadComponent: () => import('./review/meetings-page').then((m) => m.MeetingsPage) },
      { path: 'meetings/:id', title: 'LocalMinutes', loadComponent: () => import('./review/meetings-page').then((m) => m.MeetingsPage) },
      { path: 'search', title: 'Search – LocalMinutes', loadComponent: () => import('./review/search-page').then((m) => m.SearchPage) },
      { path: 'ask', title: 'Ask – LocalMinutes', loadComponent: () => import('./review/ask-page').then((m) => m.AskPage) },
      { path: 'actions', title: 'Action items – LocalMinutes', loadComponent: () => import('./review/actions-page').then((m) => m.ActionsPage) },
      { path: 'people', title: 'People – LocalMinutes', loadComponent: () => import('./review/people-page').then((m) => m.PeoplePage) },
      { path: 'models', title: 'Models – LocalMinutes', loadComponent: () => import('./review/models-page').then((m) => m.ModelsPage) },
      {
        path: 'preferences',
        title: 'Settings – LocalMinutes',
        data: { embedded: true },
        loadComponent: () => import('./settings/settings-page').then((m) => m.SettingsPage),
      },
    ],
  },
  { path: '**', redirectTo: 'meetings' },
];
