export default {
  id: "artisan.shell-environment",
  async setup(ctx) {
    await ctx.shell.hook("create.before", (event) => {
      for (const [name, value] of Object.entries(ctx.options)) {
        if (value === null) delete event.env[name]
        else event.env[name] = value
      }
    })
  },
}
