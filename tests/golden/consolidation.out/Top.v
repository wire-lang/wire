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
    wire [3:0] _t14 = c + 4'd1;
    wire [3:0] _t10;
    wire [3:0] _t12;
    wire _t22;
    wire [3:0] _t16 = p[3:0];
    /* verilator lint_off UNUSEDSIGNAL */
    wire [3:0] _t18 = p[7:4];
    /* verilator lint_on UNUSEDSIGNAL */
    wire [7:0] _t20 = {_t14, _t16};
    wire held = ~b;
    always @(posedge clk) begin
        if (rst) begin
            c <= 4'd0;
            p <= 8'd0;
        end else begin
            c <= _t14;
            p <= _t20;
        end
    end
    Pick__K_0 _i0 (.a(a), .y(_t10));
    Pass__W_4 picked (.a(_t10), .y(_t12));
    Slow _i2 (.clk_half(clk_half), .rst_half(rst_half), .a(held), .y(_t22));
    assign now = c;
    assign soon = _t14;
    assign pair = p;
    assign low = _t12;
    assign slow = _t22;
endmodule
