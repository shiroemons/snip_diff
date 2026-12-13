export default {
  testDir: '.',
  testMatch: /.*\.bench\.ts/,
  timeout: 300000,
  workers: 1,
  fullyParallel: false,
  reporter: [['list']],
};
