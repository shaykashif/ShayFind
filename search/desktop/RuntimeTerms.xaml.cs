using System;
using System.IO;
using System.Security.Cryptography;
using System.Text;
using System.Windows;

namespace ShayFind;

internal partial class RuntimeTerms : Window
{
    internal RuntimeTerms(string terms)
    {
        InitializeComponent();
        Conditions.Text = terms;
    }

    private void Accept(object sender, RoutedEventArgs e) => DialogResult = true;

    internal static bool Ready()
    {
        var root = AppContext.BaseDirectory;
#if !SHAYFIND_NATIVE
        if (!Directory.Exists(Path.Combine(root, "python"))) return true;
#endif
        var profile = Environment.GetEnvironmentVariable("SHAYFIND_TEST_HOME")
            ?? Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "ShayFind");
        return Confirm(profile, File.ReadAllText(Path.Combine(root, "WINDOWS-RUNTIME.txt"), Encoding.UTF8),
            terms => new RuntimeTerms(terms).ShowDialog() == true);
    }

    internal static bool Confirm(string profile, string terms, Func<string, bool> ask)
    {
        if (string.IsNullOrWhiteSpace(terms)) throw new IOException("The Windows runtime notice is missing.");
        using var hash = SHA256.Create();
        string revision = Convert.ToBase64String(hash.ComputeHash(Encoding.UTF8.GetBytes(terms)));
        string record = Path.Combine(profile, "runtime-terms.txt");
        if (File.Exists(record) && File.ReadAllText(record) == revision) return true;
        if (!ask(terms)) return false;
        Directory.CreateDirectory(profile);
        File.WriteAllText(record, revision);
        return true;
    }
}
