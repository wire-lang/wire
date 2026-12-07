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
    wire [3:0] c_u = $unsigned(c);
    wire [16:0] inc_1_out;
    wire [16:0] r = inc_1_out;
    wire [15:0] p = {8'd0, a} * {8'd0, b};
    wire [7:0] inc_0_out;
    wire [7:0] n = inc_0_out;
    wire [16:0] s = {1'b0, p_s1} + {1'b0, {8'd0, n}};
    always @(posedge clk) begin
        p_s1 <= p;
        s_s2 <= s;
        c_s1 <= c_u;
        c_s2 <= c_s1;
        c_s3 <= c_s2;
    end
    inc__T_u8 inc_0 (.clk(clk), .rst(rst), .x(a), .out(inc_0_out));
    inc__T_u17 inc_1 (.clk(clk), .rst(rst), .x(s_s2), .out(inc_1_out));
    assign out = {r, $signed(c_s3) < $signed(4'd0)};
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
