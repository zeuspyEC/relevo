namespace ClaudeBandeja;

internal static class Program
{
    private const string ShowEventName = @"Local\ClaudeBandeja.ShowPanel";

    [System.Runtime.InteropServices.DllImport("user32.dll")]
    private static extern bool AllowSetForegroundWindow(int processId);

    [STAThread]
    private static void Main(string[] args)
    {
        using var mutex = new Mutex(true, @"Local\ClaudeBandeja.SingleInstance", out var isNew);
        if (!isNew)
        {
            // Ya hay una instancia en la bandeja: pedirle que muestre su panel.
            try
            {
                AllowSetForegroundWindow(-1); // deja que la instancia abierta traiga su panel al frente
                using var ev = EventWaitHandle.OpenExisting(ShowEventName);
                ev.Set();
            }
            catch { }
            return;
        }

        using var showEvent = new EventWaitHandle(false, EventResetMode.AutoReset, ShowEventName);

        Demo.On = args.Contains("--demo");
        ApplicationConfiguration.Initialize();
        Application.ThreadException += (_, e) => Log.Write("UI: " + e.Exception);
        AppDomain.CurrentDomain.UnhandledException += (_, e) => Log.Write("fatal: " + e.ExceptionObject);

        var app = new TrayApp(showPanelOnStart: args.Contains("--show"));
        var waiter = new Thread(() =>
        {
            while (showEvent.WaitOne())
                app.RequestShowPanel();
        }) { IsBackground = true, Name = "ShowPanelListener" };
        waiter.Start();

        Application.Run(app);
    }
}
