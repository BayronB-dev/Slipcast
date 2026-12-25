/** Trazos de Tabler Icons 3.61 (MIT, © Paweł Kuna), sobre una cuadrícula de 24. */
export const icons = {
  back: "M5 12l14 0M5 12l6 6M5 12l6 -6",
  home: "M5 12l-2 0l9 -9l9 9l-2 0M5 12v7a2 2 0 0 0 2 2h10a2 2 0 0 0 2 -2v-7M9 21v-6a2 2 0 0 1 2 -2h2a2 2 0 0 1 2 2v6",
  recents: "M12 4l-8 4l8 4l8 -4l-8 -4M4 12l8 4l8 -4M4 16l8 4l8 -4",
  keyboard: "M2 8a2 2 0 0 1 2 -2h16a2 2 0 0 1 2 2v8a2 2 0 0 1 -2 2h-16a2 2 0 0 1 -2 -2l0 -8M6 10l0 .01M10 10l0 .01M14 10l0 .01M18 10l0 .01M6 14l0 .01M18 14l0 .01M10 14l4 .01",
  file: "M14 3v4a1 1 0 0 0 1 1h4M17 21h-10a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2h7l5 5v11a2 2 0 0 1 -2 2M12 11v6M9.5 13.5l2.5 -2.5l2.5 2.5",
  close: "M18 6l-12 12M6 6l12 12",
  grip: "M4 9a1 1 0 1 0 2 0a1 1 0 1 0 -2 0M4 15a1 1 0 1 0 2 0a1 1 0 1 0 -2 0M11 9a1 1 0 1 0 2 0a1 1 0 1 0 -2 0M11 15a1 1 0 1 0 2 0a1 1 0 1 0 -2 0M18 9a1 1 0 1 0 2 0a1 1 0 1 0 -2 0M18 15a1 1 0 1 0 2 0a1 1 0 1 0 -2 0",
  save: "M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2 -2v-2M7 11l5 5l5 -5M12 4l0 12",
  play: "M7 4v16l13 -8l-13 -8",
  done: "M3 12a9 9 0 1 0 18 0a9 9 0 1 0 -18 0M9 12l2 2l4 -4",
  refresh: "M20 11a8.1 8.1 0 0 0 -15.5 -2m-.5 -4v4h4M4 13a8.1 8.1 0 0 0 15.5 2m.5 4v-4h-4",
  tv: "M3 9a2 2 0 0 1 2 -2h14a2 2 0 0 1 2 2v9a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-9M16 3l-4 4l-4 -4",
} as const;

export type IconName = keyof typeof icons;
