`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire rst_pix,
    input wire signed [7:0] a,
    input wire signed [7:0] b,
    output wire signed [31:0] p,
    output wire locked,
    output wire [7:0] frame,
    inout wire led
);
    wire clk_pix;
    wire clk_fb;
    reg [7:0] count;
    initial count = 8'd0;
    wire [7:0] _t0 = $unsigned(a);
    wire [7:0] _t1 = $unsigned(b);
    wire signed [31:0] _i1_p;
    wire [31:0] _t9 = $unsigned(_i1_p);
    wire [31:0] _t2 = _t9;
    wire _t5;
    wire _t3 = _t5;
    wire [7:0] _t4 = count;
    wire [7:0] _t7 = _t0;
    wire [7:0] _t8 = _t1;
    wire [7:0] _t10 = 8'd1;
    wire [7:0] _t11 = count + _t10;
    wire _t13 = count[7];
    wire _t12 = _t13;
    always @(posedge clk_pix) begin
        if (rst_pix) begin
            count <= 8'd0;
        end else begin
            count <= _t11;
        end
    end
    PLLE2_BASE #(.CLKFBOUT_MULT(10), .CLKOUT0_DIVIDE(40), .BANDWIDTH("OPTIMIZED")) pll (.CLKIN1(clk), .CLKFBIN(clk_fb), .CLKOUT0(clk_pix), .CLKFBOUT(clk_fb), .LOCKED(_t5));
    wire signed [7:0] _i1_a = $signed(_t7);
    wire signed [7:0] _i1_b = $signed(_t8);
    dsp_mac #(.WIDTH(8)) _i1 (.clk(clk), .rst(rst), .a(_i1_a), .b(_i1_b), .p(_i1_p));
    Pad _i2 (.o(_t12), .io(led));
    assign p = $signed(_t2);
    assign locked = _t3;
    assign frame = _t4;
endmodule
