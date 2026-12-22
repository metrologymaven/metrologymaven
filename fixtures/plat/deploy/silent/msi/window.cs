// Shows a window for some seconds, as an installer must not when nobody is there.
using System;
using System.Windows.Forms;

static class Window
{
    [STAThread]
    static void Main()
    {
        var form = new Form { Text = "Continue?" };
        var timer = new Timer { Interval = 8000 };
        timer.Tick += (sender, args) => form.Close();
        timer.Start();
        Application.Run(form);
    }
}
