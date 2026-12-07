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
    wire [3:0] soon_t0 = c + 4'd1;
    wire [3:0] Pick_0_y;
    wire [3:0] picked_y;
    wire Slow_0_y;
    wire held = ~b;
    always @(posedge clk) begin
        if (rst) begin
            c <= 4'd0;
            p <= 8'd0;
        end else begin
            c <= soon_t0;
            p <= {soon_t0, p[3:0]};
        end
    end
    Pick__K_0 Pick_0 (.a(a), .y(Pick_0_y));
    Pass__W_4 picked (.a(Pick_0_y), .y(picked_y));
    Slow Slow_0 (.clk_half(clk_half), .rst_half(rst_half), .a(held), .y(Slow_0_y));
    assign now = c;
    assign soon = soon_t0;
    assign pair = p;
    assign low = picked_y;
    assign slow = Slow_0_y;
endmodule
