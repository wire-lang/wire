// stable::<u<3>, Sys>  (<std>/root.wire)
`timescale 1ns / 1ns
module stable__T_u3__D_Sys (
    input wire clk,
    input wire rst,
    input wire [2:0] x,
    output wire y
);
    reg armed;
    initial armed = 1'b0;
    wire [2:0] delay_0_y;
    delay__N_1__T_u3__D_Sys delay_0 (.clk(clk), .x(x), .y(delay_0_y));
    always @(posedge clk) begin
        if (rst) begin
            armed <= 1'b0;
        end else begin
            armed <= 1'b1;
        end
    end
    assign y = ~armed | (x == delay_0_y);
endmodule
