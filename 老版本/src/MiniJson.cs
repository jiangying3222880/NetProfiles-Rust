using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.Text;

namespace NetProfiles
{
    /// <summary>极简 JSON 序列化/解析（仅支持本程序用到的类型）</summary>
    public static class MiniJson
    {
        public static string Serialize(object value)
        {
            StringBuilder sb = new StringBuilder(256);
            WriteValue(sb, value);
            return sb.ToString();
        }

        public static object Deserialize(string json)
        {
            if (string.IsNullOrEmpty(json)) return null;
            Parser p = new Parser(json);
            return p.Parse();
        }

        static void WriteValue(StringBuilder sb, object value)
        {
            if (value == null) { sb.Append("null"); return; }
            if (value is string) { WriteString(sb, (string)value); return; }
            if (value is bool) { sb.Append(((bool)value) ? "true" : "false"); return; }
            if (value is int) { sb.Append(((int)value).ToString(CultureInfo.InvariantCulture)); return; }
            if (value is long) { sb.Append(((long)value).ToString(CultureInfo.InvariantCulture)); return; }
            if (value is double) { sb.Append(((double)value).ToString("R", CultureInfo.InvariantCulture)); return; }

            IDictionary<string, object> dict = value as IDictionary<string, object>;
            if (dict != null)
            {
                sb.Append('{');
                bool first = true;
                foreach (KeyValuePair<string, object> kv in dict)
                {
                    if (!first) sb.Append(',');
                    first = false;
                    WriteString(sb, kv.Key);
                    sb.Append(':');
                    WriteValue(sb, kv.Value);
                }
                sb.Append('}');
                return;
            }

            IEnumerable list = value as IEnumerable;
            if (list != null)
            {
                sb.Append('[');
                bool f = true;
                foreach (object item in list)
                {
                    if (!f) sb.Append(',');
                    f = false;
                    WriteValue(sb, item);
                }
                sb.Append(']');
                return;
            }

            sb.Append("null");
        }

        static void WriteString(StringBuilder sb, string s)
        {
            sb.Append('"');
            foreach (char c in s)
            {
                switch (c)
                {
                    case '"': sb.Append("\\\""); break;
                    case '\\': sb.Append("\\\\"); break;
                    case '\b': sb.Append("\\b"); break;
                    case '\f': sb.Append("\\f"); break;
                    case '\n': sb.Append("\\n"); break;
                    case '\r': sb.Append("\\r"); break;
                    case '\t': sb.Append("\\t"); break;
                    default:
                        if (c < ' ') sb.Append("\\u").Append(((int)c).ToString("x4"));
                        else sb.Append(c);
                        break;
                }
            }
            sb.Append('"');
        }

        private class Parser
        {
            private readonly string s;
            private int i;

            public Parser(string json) { s = json; i = 0; }

            public object Parse()
            {
                SkipWs();
                object v = ParseValue();
                SkipWs();
                if (i < s.Length) throw new Exception("JSON 末尾有多余字符");
                return v;
            }

            void SkipWs()
            {
                while (i < s.Length && char.IsWhiteSpace(s[i])) i++;
            }

            object ParseValue()
            {
                if (i >= s.Length) throw new Exception("JSON 意外结束");
                char c = s[i];
                if (c == '{') return ParseObject();
                if (c == '[') return ParseArray();
                if (c == '"') return ParseString();
                if (c == 't') { Expect("true"); return (object)true; }
                if (c == 'f') { Expect("false"); return (object)false; }
                if (c == 'n') { Expect("null"); return null; }
                return ParseNumber();
            }

            Dictionary<string, object> ParseObject()
            {
                Dictionary<string, object> d = new Dictionary<string, object>();
                i++; // 跳过 {
                SkipWs();
                if (i < s.Length && s[i] == '}') { i++; return d; }
                while (true)
                {
                    SkipWs();
                    if (i >= s.Length || s[i] != '"') throw new Exception("JSON 对象的键必须是字符串");
                    string key = ParseString();
                    SkipWs();
                    if (i >= s.Length || s[i] != ':') throw new Exception("JSON 对象缺少冒号");
                    i++;
                    SkipWs();
                    d[key] = ParseValue();
                    SkipWs();
                    if (i >= s.Length) throw new Exception("JSON 对象未闭合");
                    if (s[i] == ',') { i++; continue; }
                    if (s[i] == '}') { i++; return d; }
                    throw new Exception("JSON 对象格式错误");
                }
            }

            List<object> ParseArray()
            {
                List<object> list = new List<object>();
                i++; // 跳过 [
                SkipWs();
                if (i < s.Length && s[i] == ']') { i++; return list; }
                while (true)
                {
                    SkipWs();
                    list.Add(ParseValue());
                    SkipWs();
                    if (i >= s.Length) throw new Exception("JSON 数组未闭合");
                    if (s[i] == ',') { i++; continue; }
                    if (s[i] == ']') { i++; return list; }
                    throw new Exception("JSON 数组格式错误");
                }
            }

            string ParseString()
            {
                i++; // 跳过开头引号
                StringBuilder sb = new StringBuilder();
                while (i < s.Length)
                {
                    char c = s[i];
                    if (c == '"') { i++; return sb.ToString(); }
                    if (c == '\\')
                    {
                        i++;
                        if (i >= s.Length) break;
                        char e = s[i];
                        switch (e)
                        {
                            case '"': sb.Append('"'); break;
                            case '\\': sb.Append('\\'); break;
                            case '/': sb.Append('/'); break;
                            case 'b': sb.Append('\b'); break;
                            case 'f': sb.Append('\f'); break;
                            case 'n': sb.Append('\n'); break;
                            case 'r': sb.Append('\r'); break;
                            case 't': sb.Append('\t'); break;
                            case 'u':
                                if (i + 4 < s.Length)
                                {
                                    int code = int.Parse(s.Substring(i + 1, 4), NumberStyles.HexNumber);
                                    sb.Append((char)code);
                                    i += 4;
                                }
                                break;
                            default: sb.Append(e); break;
                        }
                        i++;
                    }
                    else
                    {
                        sb.Append(c);
                        i++;
                    }
                }
                throw new Exception("JSON 字符串未闭合");
            }

            object ParseNumber()
            {
                int start = i;
                while (i < s.Length && "0123456789+-.eE".IndexOf(s[i]) >= 0) i++;
                string num = s.Substring(start, i - start);
                int iv;
                if (int.TryParse(num, NumberStyles.Integer, CultureInfo.InvariantCulture, out iv)) return (object)iv;
                double dv;
                if (double.TryParse(num, NumberStyles.Float, CultureInfo.InvariantCulture, out dv)) return (object)dv;
                throw new Exception("JSON 数字格式错误: " + num);
            }

            void Expect(string word)
            {
                if (i + word.Length > s.Length || s.Substring(i, word.Length) != word)
                    throw new Exception("JSON 格式错误（位置 " + i + "）");
                i += word.Length;
            }
        }
    }
}
