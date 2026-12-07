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
    wire [15:0] p = {8'd0, a} * {8'd0, b};
    wire [7:0] _t9;
    wire [7:0] n = _t9;
    wire [16:0] s = {1'b0, p_s1} + {1'b0, {8'd0, n}};
    always @(posedge clk) begin
        p_s1 <= p;
        s_s2 <= s;
        c_s1 <= _t2;
        c_s2 <= c_s1;
        c_s3 <= c_s2;
    end
    inc__T_u8 _i0 (.clk(clk), .rst(rst), .x(a), .out(_t9));
    inc__T_u17 _i1 (.clk(clk), .rst(rst), .x(s_s2), .out(_t19));
    assign out = {r, $signed(c_s3) < $signed(4'd0)};
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
