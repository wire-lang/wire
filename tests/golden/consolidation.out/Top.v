`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire clk_half,
    input wire rst_half,
    input wire [7:0] a,
    input wire b,
    output wire [3:0] now,
    output wire [3:0] soon,
    output wire [7:0] pair,
    output wire [3:0] low,
    output wire slow
);
    reg [3:0] c;
    initial c = 4'd0;
    reg [7:0] p;
    initial p = 8'd0;
    wire [3:0] _t2 = c;
    wire [3:0] _t13 = 4'd1;
    wire [3:0] _t14 = c + _t13;
    wire [3:0] _t15 = _t14;
    wire [3:0] _t3 = _t15;
    wire [7:0] _t4 = p;
    wire [7:0] _t9 = a;
    wire [3:0] _t10;
    wire [3:0] _t11 = _t10;
    wire [3:0] _t12;
    wire [3:0] _t5 = _t12;
    wire _t22;
    wire _t6 = _t22;
    wire [3:0] _t16 = p[3:0];
    wire [3:0] _t17 = _t16;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [3:0] _t18 = p[7:4];
    /* verilator lint_on UNUSEDSIGNAL */
    wire [3:0] _t19 = _t15;
    wire [7:0] _t20 = {_t19, _t17};
    wire _t24 = ~b;
    wire held = _t24;
    wire _t21 = held;
    always @(posedge clk) begin
        if (rst) begin
            c <= 4'd0;
            p <= 8'd0;
        end else begin
            c <= _t14;
            p <= _t20;
        end
    end
    Pick__K_0 _i0 (.a(_t9), .y(_t10));
    Pass__W_4 picked (.a(_t11), .y(_t12));
    Slow _i2 (.clk_half(clk_half), .rst_half(rst_half), .a(_t21), .y(_t22));
    assign now = _t2;
    assign soon = _t3;
    assign pair = _t4;
    assign low = _t5;
    assign slow = _t6;
endmodule
