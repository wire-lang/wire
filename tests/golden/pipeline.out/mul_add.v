`timescale 1ns / 1ns
module mul_add (
    input wire clk,
    input wire rst,
    input wire [7:0] a,
    input wire [7:0] b,
    input wire signed [3:0] c,
    output wire [17:0] out
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    reg [15:0] p_s1;
    reg [16:0] s_s2;
    reg [3:0] c_s1;
    reg [3:0] c_s2;
    reg [3:0] c_s3;
    wire [3:0] _t2 = $unsigned(c);
    wire [16:0] _t19;
    wire [16:0] r = _t19;
    wire [3:0] _t24 = 4'd0;
    wire _t25 = $signed(c_s3) < $signed(_t24);
    wire [17:0] _t26 = {r, _t25};
    wire [17:0] _t3 = _t26;
    wire [15:0] _t4 = {8'd0, a};
    wire [15:0] _t5 = {8'd0, b};
    wire [15:0] _t6 = _t4 * _t5;
    wire [15:0] p = _t6;
    wire [7:0] _t8 = a;
    wire [7:0] _t9;
    wire [7:0] n = _t9;
    wire [15:0] _t12 = {8'd0, n};
    wire [16:0] _t13 = {1'd0, p_s1};
    wire [16:0] _t14 = {1'd0, _t12};
    wire [16:0] _t15 = _t13 + _t14;
    wire [16:0] s = _t15;
    wire [16:0] _t18 = s_s2;
    always @(posedge clk) begin
        p_s1 <= p;
        s_s2 <= s;
        c_s1 <= _t2;
        c_s2 <= c_s1;
        c_s3 <= c_s2;
    end
    inc__T_u8 _i0 (.clk(clk), .rst(rst), .x(_t8), .out(_t9));
    inc__T_u17 _i1 (.clk(clk), .rst(rst), .x(_t18), .out(_t19));
    assign out = _t3;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
